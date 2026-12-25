//! From a selection and an action to the new text, evaluated again: the
//! object must be where the preview showed it.

use mesher::{RenderOptions, Shape};
use scad_eval::{EvalOptions, Evaluator};
use scad_syntax::edit::{BooleanOp, apply_edits};

use super::combine::Combine;
use super::delete::Delete;
use super::duplicate::Duplicate;
use super::insert::{Insert, Kind};
use super::mirror::Mirror;
use super::move_tool::Move;
use super::rotate::Rotate;
use super::scale::Scale;
use super::*;
use crate::history::History;

const FILE: &str = "model.scad";

pub(super) struct Rendered {
    pub text: String,
    /// The solid, or the filled 2D drawing.
    pub model: Option<Mesh>,
    pub provenance: Option<Provenance>,
}

pub(super) fn render(text: &str) -> Rendered {
    let mut evaluator = Evaluator::new(EvalOptions::default());
    let (nodes, error) = evaluator.run(Path::new(FILE), text);
    assert!(error.is_none(), "{text}");
    let mut output = mesher::render(&nodes, &RenderOptions::default()).expect("render");
    let provenance = Provenance::take(&mut output, &evaluator);
    Rendered {
        text: text.to_owned(),
        model: match output.shape {
            Shape::Solid(mesh) | Shape::Planar { fill: mesh, .. } => Some(mesh),
            Shape::Empty => None,
        },
        provenance,
    }
}

pub(super) fn range_of(text: &str, code: &str) -> TextRange {
    let start = text.find(code).expect("code in the text");
    TextRange::new(
        u32::try_from(start).expect("offset").into(),
        u32::try_from(start + code.len()).expect("offset").into(),
    )
}

impl Rendered {
    pub fn object_at(&self, range: TextRange) -> Result<Object, String> {
        let provenance = self.provenance.as_ref().expect("provenance");
        let selection = provenance
            .select_statement(Path::new(FILE), range)
            .expect("the statement makes something");
        let model = self.model.as_ref().expect("model");
        Object::new(Path::new(FILE), &self.text, model, provenance, &selection)
    }

    pub fn object(&self, code: &str) -> Result<Object, String> {
        self.object_at(range_of(&self.text, code))
    }

    /// The triangles made by a statement.
    fn part(&self, range: TextRange) -> Mesh {
        let provenance = self.provenance.as_ref().expect("provenance");
        let selection = provenance
            .select_statement(Path::new(FILE), range)
            .expect("the statement makes something");
        let model = self.model.as_ref().expect("model");
        let part = provenance.highlight(model, &[selection.current().source]);
        Mesh::from_triangle_soup(part.triangles())
    }
}

const NOTHING: Result<Object, String> = Err(String::new());

struct Outcome {
    change: Change,
    after: Rendered,
    followed: Option<TextRange>,
    preview: Option<Mesh>,
}

impl Outcome {
    /// The code selected after the change.
    fn selected(&self) -> &str {
        &self.after.text[self.followed.expect("something is selected")]
    }
}

fn run_on(
    before: &Rendered,
    tool: &dyn Tool,
    object: &Result<Object, String>,
    second: &Result<Object, String>,
) -> Outcome {
    let target = Target {
        object,
        second,
        elements: None,
        code: None,
    };
    assert_eq!(tool.availability(&target), Ok(()));
    let change = tool.edit(&target, &before.text).expect("edit");
    let text = apply_edits(&before.text, &change.edits).expect("apply");
    let followed = change.follow.find(&text, &change.edits);
    let preview = tool.preview(&target).map(|preview| match preview {
        Preview::Object(motions) => target.object().expect("object").moved(&motions),
        Preview::Mesh(mesh) => mesh,
    });
    Outcome {
        change,
        after: render(&text),
        followed,
        preview,
    }
}

fn run(before: &str, code: &str, tool: &dyn Tool) -> Outcome {
    let before = render(before);
    let object = before.object(code);
    run_on(&before, tool, &object, &NOTHING)
}

/// Same points and same volume, however the faces are divided in triangles.
pub(super) fn assert_same(found: &Mesh, expected: &Mesh, what: &str) {
    const NEAR: f64 = 1e-4;
    let near = |a: &Mesh, b: &Mesh| {
        a.vertices
            .iter()
            .all(|p| b.vertices.iter().any(|q| p.distance(*q) < NEAR))
    };
    assert!(!expected.is_empty(), "nothing to compare: {what}");
    assert!(
        near(found, expected) && near(expected, found),
        "{what}: found {:?}, expected {:?}",
        found.bounds(),
        expected.bounds()
    );
    assert!(
        (found.volume() - expected.volume()).abs() < 1e-2,
        "{what}: volume {} instead of {}",
        found.volume(),
        expected.volume()
    );
}

/// Runs a tool and checks that the preview told the truth.
fn check(before: &str, code: &str, tool: &dyn Tool) -> Outcome {
    let outcome = run(before, code, tool);
    let what = format!("{} on {before:?}: {:?}", tool.label(), outcome.after.text);
    let range = outcome.followed.expect("something is selected");
    let preview = outcome.preview.as_ref().expect("preview");
    assert_same(&outcome.after.part(range), preview, &what);
    outcome
}

/// Ways to write an object inside something else.
pub(super) const PARENTS: [&str; 7] = [
    "@",
    "rotate([0, 0, 90]) @",
    "translate([5, 6, 7]) rotate([30, 40, 50]) { @ }",
    "mirror([1, 0, 0]) rotate([20, 0, 0]) @",
    "scale(2) rotate([0, 45, 0]) @",
    "union() { @ translate([100, 0, 0]) cube(1); }",
    "module part() { @ } rotate([0, 90, 0]) part();",
];
/// Parents that change the shape of what is inside.
pub(super) const STRETCHING: [&str; 2] = [
    "scale([1, 2, 3]) rotate([0, 0, 30]) @",
    "rotate([10, 20, 30]) scale([2, 1, 1]) { @ }",
];
/// Objects with a shape that tells their orientation.
const OBJECTS: [&str; 6] = [
    "cube([1, 2, 3]);",
    "translate([1, 2, 3]) cube([1, 2, 3]);",
    "translate([1, 2, 3]) rotate([0, 0, 30]) cube([1, 2, 3]);",
    "color(\"red\") translate([4, 0, 0]) cube([1, 2, 3]);",
    "rotate([10, 20, 30]) translate([4, 0, 0]) cube([1, 2, 3]);",
    "difference() { cube([4, 5, 6]); translate([1, 1, 1]) cube([1, 2, 9]); }",
];

#[test]
fn objects_go_where_the_preview_shows_them() {
    let tools: [&dyn Tool; 6] = [
        &Move::by(Axes::World, [5.0, -3.0, 0.5]),
        &Move::by(Axes::Own, [0.0, 7.0, 0.0]),
        &Rotate::by(Axes::World, 0, 35.0),
        &Rotate::by(Axes::Own, 1, -20.0),
        &Mirror::along(Axes::World, 1),
        &Mirror::along(Axes::Own, 0),
    ];
    for parent in PARENTS {
        for code in OBJECTS {
            let before = parent.replace('@', code);
            for tool in tools {
                check(&before, code, tool);
            }
            check(&before, code, &Scale::by([1.5, 2.0, 0.5]));
            check(&before, code, &Duplicate::at([50.0, 0.0, 1.0]));
        }
    }
}

#[test]
fn inside_something_stretched() {
    for parent in STRETCHING {
        for code in OBJECTS {
            let before = parent.replace('@', code);
            check(&before, code, &Move::by(Axes::World, [5.0, -3.0, 0.5]));
            check(&before, code, &Rotate::by(Axes::Own, 2, 25.0));
            check(&before, code, &Mirror::along(Axes::Own, 0));
            check(&before, code, &Scale::by([1.5, 2.0, 0.5]));
            // A rotation around an axis of the world would deform the object.
            let rendered = render(&before);
            let object = rendered.object(code);
            let target = Target {
                object: &object,
                second: &NOTHING,
                elements: None,
                code: None,
            };
            let rotate = Rotate::by(Axes::World, 2, 25.0);
            assert_eq!(rotate.edit(&target, &before), Err(STRETCHED.to_owned()));
            assert!(rotate.handles(&target).is_empty());
            assert_eq!(rotate.preview(&target), None);
        }
    }
}

#[test]
fn drawings_move_in_their_plane() {
    let before = "difference() {\n  square(20);\n  translate([5, 5]) circle(d = 4);\n}\n";
    let hole = "translate([5, 5]) circle(d = 4);";
    let step = Move::by(Axes::World, [3.0, 2.0, 0.0]);
    assert_eq!(
        run(before, hole, &step).after.text,
        before.replace("[5, 5]", "[8, 7]")
    );
    check("square([1, 2]);", "square([1, 2]);", &step);
    let turn = Rotate::by(Axes::World, 2, 30.0);
    check("square([1, 2]);", "square([1, 2]);", &turn);

    let rendered = render(before);
    let object = rendered.object(hole);
    let target = Target {
        object: &object,
        second: &NOTHING,
        elements: None,
        code: None,
    };
    let out: [&dyn Tool; 3] = [
        &Move::by(Axes::World, [0.0, 0.0, 1.0]),
        &Rotate::by(Axes::World, 0, 30.0),
        &Duplicate::at([0.0, 0.0, 5.0]),
    ];
    for tool in out {
        assert_eq!(tool.edit(&target, before), Err(OUT_OF_PLANE.to_owned()));
    }
}

#[test]
fn a_movement_in_the_model_is_the_one_asked() {
    let code = "cube([1, 2, 3]);";
    for parent in PARENTS.into_iter().chain(STRETCHING) {
        let before = render(&parent.replace('@', code));
        let old = before.part(range_of(&before.text, code)).bounds();
        let object = before.object(code);
        let movement = Move::by(Axes::World, [5.0, -3.0, 0.5]);
        let outcome = run_on(&before, &movement, &object, &NOTHING);
        let new = outcome.after.part(outcome.followed.expect("selected"));
        let moved = new.bounds().center() - old.center();
        assert!(
            moved.distance(DVec3::new(5.0, -3.0, 0.5)) < 1e-4,
            "{parent}: {moved}"
        );
    }
}

#[test]
fn the_code_is_what_a_person_would_write() {
    let text = |before: &str, code: &str, tool: &dyn Tool| run(before, code, tool).after.text;
    let step = Move::by(Axes::World, [5.0, 0.0, 0.0]);
    assert_eq!(
        text("cube(1);\n", "cube(1);", &step),
        "translate([5, 0, 0]) cube(1);\n"
    );
    // A second movement adds up with the first one.
    let moved = "translate([5, 0, 0]) cube(1);";
    assert_eq!(text(moved, moved, &step), "translate([10, 0, 0]) cube(1);");
    assert_eq!(
        text(moved, "cube(1);", &step),
        "translate([10, 0, 0]) cube(1);"
    );
    // Back to where it was.
    let back = Move::by(Axes::World, [-5.0, 0.0, 0.0]);
    assert_eq!(text(moved, moved, &back), "cube(1);");
    // Around the origin of the object, not that of the world.
    let turn = Rotate::by(Axes::World, 2, 30.0);
    assert_eq!(
        text(moved, moved, &turn),
        "translate([5, 0, 0]) rotate([0, 0, 30]) cube(1);"
    );
    // A movement along X in the model is along -Y in here.
    assert_eq!(
        text("rotate([0, 0, 90]) cube(1);", "cube(1);", &step),
        "rotate([0, 0, 90]) translate([0, -5, 0]) cube(1);"
    );
}

#[test]
fn the_object_stays_selected() {
    let step = Move::by(Axes::World, [5.0, 0.0, 0.0]);
    let turn = Rotate::by(Axes::World, 2, 30.0);
    let moved = "translate([5, 0, 0]) cube(1);";
    // What is written around the object becomes part of it…
    assert_eq!(run("cube(1);", "cube(1);", &step).selected(), moved);
    // …and so does what is written inside it.
    assert_eq!(
        run(moved, moved, &turn).selected(),
        "translate([5, 0, 0]) rotate([0, 0, 30]) cube(1);"
    );
    // A movement of the call around leaves the selection where it is.
    assert_eq!(run(moved, "cube(1);", &step).selected(), "cube(1);");
}

#[test]
fn copies_are_counted_and_all_move() {
    let code = "cube(1);";
    let before = "for (i = [0:3]) translate([i * 10, 0, 0]) cube(1);";
    let step = Move::by(Axes::World, [0.0, 2.0, 0.0]);
    let outcome = check(before, code, &step);
    assert_eq!(outcome.change.copies, 4);
    // The loop as a whole is one object.
    assert_eq!(check(before, before, &step).change.copies, 1);
    let module = "module part() { cube(1); }\npart();\ntranslate([9, 0, 0]) part();\n";
    assert_eq!(check(module, code, &step).change.copies, 2);
    assert_eq!(check(module, "part();", &step).change.copies, 1);
}

#[test]
fn copies_turned_differently_move_as_shown() {
    let before = "for (a = [0, 90]) rotate([0, 0, a]) translate([10, 0, 0]) cube([1, 2, 3]);";
    let step = Move::by(Axes::World, [0.0, 4.0, 0.0]);
    let outcome = check(before, "cube([1, 2, 3]);", &step);
    assert_eq!(outcome.change.copies, 2);
    // The first copy is the one that moves as asked: the other follows it.
    assert_eq!(
        outcome.after.text,
        "for (a = [0, 90]) rotate([0, 0, a]) translate([10, 4, 0]) cube([1, 2, 3]);"
    );
}

#[test]
fn a_hole_moves() {
    let hole = "translate([1, 1, -1]) cube([1, 1, 9]);";
    let before = format!("difference() {{\n  cube(5);\n  {hole}\n}}\n");
    let step = Move::by(Axes::World, [1.0, 0.0, 0.0]);
    let outcome = run(&before, hole, &step);
    assert_eq!(outcome.selected(), "translate([2, 1, -1]) cube([1, 1, 9]);");
    let walls = outcome.after.part(outcome.followed.expect("selected"));
    assert_eq!(walls.bounds().min.x, 2.0);
    assert_eq!(walls.bounds().max.x, 3.0);
}

#[test]
fn a_box_with_a_hole_from_an_empty_file() {
    // Insert a cube.
    let empty = render("");
    let cube = Insert {
        size: [20.0, 20.0, 10.0],
        ..Insert::default()
    };
    let step = run_on(&empty, &cube, &NOTHING, &NOTHING);
    assert_eq!(step.after.text, "cube([20, 20, 10]);\n");
    assert_eq!(step.selected(), "cube([20, 20, 10]);");

    // Insert a cylinder and move it.
    let cylinder = Insert {
        kind: Kind::Cylinder,
        ..Insert::default()
    };
    let step = run_on(&step.after, &cylinder, &NOTHING, &NOTHING);
    assert_eq!(step.selected(), "cylinder(h = 20, d = 10, $fn = 64);");
    let object = step.after.object_at(step.followed.expect("selected"));
    let movement = Move::by(Axes::World, [10.0, 10.0, -5.0]);
    let step = run_on(&step.after, &movement, &object, &NOTHING);

    // Subtract it, having selected it first.
    let object = step.after.object_at(step.followed.expect("selected"));
    let body = step.after.object("cube([20, 20, 10]);");
    let subtract = Combine::with(BooleanOp::Difference, true);
    let step = run_on(&step.after, &subtract, &object, &body);
    assert_eq!(
        step.after.text,
        "difference() {\n    cube([20, 20, 10]);\n    \
         translate([10, 10, -5]) cylinder(h = 20, d = 10, $fn = 64);\n}\n"
    );
    assert!(step.selected().starts_with("difference()"));
    let volume = step.after.model.as_ref().expect("model").volume();
    // A 64-sided circle is a little smaller than a round one.
    let hole = 32.0 * 25.0 * (std::f64::consts::TAU / 64.0).sin() * 10.0;
    assert!((volume - (4000.0 - hole)).abs() < 0.01, "{volume}");
}

#[test]
fn combining_keeps_the_order_of_the_selection() {
    let before = render("cube(2);\nsphere(1);\n");
    let (cube, sphere) = (before.object("cube(2);"), before.object("sphere(1);"));
    let difference = Combine::with(BooleanOp::Difference, false);
    let outcome = run_on(&before, &difference, &sphere, &cube);
    assert_eq!(
        outcome.after.text,
        "difference() {\n    sphere(1);\n    cube(2);\n}\n"
    );
    assert!(outcome.selected().starts_with("difference()"));
    // Without a second object there is nothing to combine.
    let target = Target {
        object: &sphere,
        second: &NOTHING,
        elements: None,
        code: None,
    };
    assert!(difference.edit(&target, &before.text).is_err());
}

#[test]
fn duplicates_and_deletes() {
    let before = "cube(1);\ntranslate([0, 9, 0]) sphere(1);\n";
    let outcome = check(before, "cube(1);", &Duplicate::at([3.0, 0.0, 0.0]));
    assert_eq!(
        outcome.after.text,
        "cube(1);\ntranslate([3, 0, 0]) cube(1);\ntranslate([0, 9, 0]) sphere(1);\n"
    );
    assert_eq!(outcome.selected(), "translate([3, 0, 0]) cube(1);");

    let outcome = run(before, "cube(1);", &Delete);
    assert_eq!(outcome.after.text, "translate([0, 9, 0]) sphere(1);\n");
    assert_eq!(outcome.followed, None);
}

#[test]
fn inserted_code() {
    let sphere = Insert {
        kind: Kind::Sphere,
        position: [1.0, 2.5, 0.0],
        ..Insert::default()
    };
    assert_eq!(
        sphere.code(),
        "translate([1, 2.5, 0]) sphere(d = 10, $fn = 64);"
    );
    let cube = Insert {
        centered: true,
        ..Insert::default()
    };
    assert_eq!(cube.code(), "cube([20, 20, 20], center = true);");
}

#[test]
fn undo_gives_back_the_exact_text() {
    let before = "// mine\r\ncube( [1,2,3] ); // body\r\n";
    let mut history = History::new(before);
    let step = Move::by(Axes::World, [5.0, 0.0, 0.0]);
    let first = run(before, "cube( [1,2,3] );", &step);
    history.record(&first.after.text);
    let object = first.after.object_at(first.followed.expect("selected"));
    let second = run_on(&first.after, &step, &object, &NOTHING);
    history.record(&second.after.text);
    assert_eq!(history.undo(), Some(first.after.text.as_str()));
    assert_eq!(history.undo(), Some(before));
    assert_eq!(history.undo(), None);
    assert_eq!(history.redo(), Some(first.after.text.as_str()));
}

#[test]
fn dragging_moves_in_steps() {
    let rendered = render("cube(1);");
    let object = rendered.object("cube(1);");
    let target = Target {
        object: &object,
        second: &NOTHING,
        elements: None,
        code: None,
    };
    let drag = |amount: f64, fine: bool, started: bool| Drag {
        started,
        amount,
        grip: 10.0,
        moved: DVec3::ZERO,
        fine,
    };
    let mut tool = Move::default();
    assert_eq!(tool.preview(&target), None);
    tool.drag(1, &drag(0.0, false, true), &target);
    tool.drag(1, &drag(3.4, false, false), &target);
    assert_eq!(
        tool.preview(&target),
        Some(Preview::Object(vec![DMat4::from_translation(DVec3::new(
            0.0, 3.0, 0.0
        ))]))
    );
    tool.reset();
    let change = tool.edit(&target, "cube(1);").expect("edit");
    assert!(change.edits.is_empty());

    // Twice as far from the origin: twice as large.
    let mut tool = Scale::default();
    tool.drag(0, &drag(0.0, false, true), &target);
    tool.drag(0, &drag(10.3, false, false), &target);
    let text = |tool: &dyn Tool| {
        let change = tool.edit(&target, "cube(1);").expect("edit");
        apply_edits("cube(1);", &change.edits).expect("apply")
    };
    assert_eq!(text(&tool), "scale([2, 2, 2]) cube(1);");

    // Dragging another ring forgets the turn around the first one.
    let mut tool = Rotate::default();
    tool.drag(0, &drag(0.0, false, true), &target);
    tool.drag(0, &drag(44.0, false, false), &target);
    tool.drag(2, &drag(0.0, false, true), &target);
    tool.drag(2, &drag(44.0, true, false), &target);
    assert_eq!(text(&tool), "rotate([0, 0, 44]) cube(1);");
}

#[test]
fn code_of_other_files_is_not_changed() {
    let rendered = render("cube(1);");
    let provenance = rendered.provenance.as_ref().expect("provenance");
    let selection = provenance.select(0).expect("selection");
    let model = rendered.model.as_ref().expect("model");
    let other = Path::new("other.scad");
    let object = Object::new(other, &rendered.text, model, provenance, &selection);
    assert!(object.is_err_and(|reason| reason.contains("model.scad")));
}

/// The viewport and the handles over it, driven by a simulated mouse on a
/// real (or software) GPU.
struct Desk {
    ctx: egui::Context,
    gpu: eframe::egui_wgpu::RenderState,
    viewport: Viewport,
    tools: Tools,
    rendered: Rendered,
    selection: Selection,
}

impl Desk {
    /// `None` without a usable GPU. The Move tool is in use on the first
    /// object of the code.
    fn new(code: &str, tool: &str) -> Option<Self> {
        use eframe::egui_wgpu::{RenderState, Renderer, RendererOptions};
        let gpu = pollster::block_on(async {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter = instance.request_adapter(&Default::default()).await.ok()?;
            let (device, queue) = adapter.request_device(&Default::default()).await.ok()?;
            let target_format = wgpu::TextureFormat::Bgra8Unorm;
            let renderer = Renderer::new(&device, target_format, RendererOptions::default());
            Some(RenderState {
                adapter,
                available_adapters: Vec::new(),
                instance,
                device,
                queue,
                target_format,
                renderer: std::sync::Arc::new(egui::mutex::RwLock::new(renderer)),
            })
        });
        let Some(gpu) = gpu else {
            eprintln!("skipped: no GPU adapter");
            return None;
        };
        let rendered = render(code);
        let range = last_statement(code).expect("statement");
        let provenance = rendered.provenance.as_ref().expect("provenance");
        let selection = provenance
            .select_statement(Path::new(FILE), range)
            .expect("selection");
        let mut viewport = Viewport::new(&gpu.device);
        let model = rendered.model.as_ref().expect("model");
        let layer = render::LayerMesh {
            kind: render::LayerKind::Model,
            mesh: model,
            colors: None,
        };
        viewport.set_layers(&gpu.device, &[layer], true);
        let mut desk = Self {
            ctx: egui::Context::default(),
            gpu,
            viewport,
            tools: Tools::default(),
            rendered,
            selection,
        };
        let index = desk.tools.tools.iter().position(|t| t.label() == tool);
        let view = Ok(view(&desk.rendered, &desk.selection));
        desk.tools.update(&view);
        assert_eq!(
            desk.tools.choose(index.expect("tool"), &view),
            ToolEvent::None
        );
        // The first frames give the widgets their places.
        desk.frame(Vec::new());
        desk.frame(Vec::new());
        Some(desk)
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> ToolEvent {
        let size = egui::vec2(800.0, 600.0);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let mut result = ToolEvent::None;
        let view = Ok(view(&self.rendered, &self.selection));
        let (viewport, tools, gpu) = (&mut self.viewport, &mut self.tools, &self.gpu);
        let mut output = self.ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    let mut response = viewport.ui(ui, gpu);
                    tools.draw_ui(ui, viewport, &mut response, &view);
                    let event = tools.handles_ui(ui, viewport, &view);
                    if event != ToolEvent::None {
                        result = event;
                    }
                });
        });
        output.textures_delta.clear();
        tools.show_preview(viewport, &gpu.device, &view, &self.ctx);
        result
    }

    /// Presses at the first point and moves to the last, a frame per point.
    fn press_and_move(&mut self, path: &[egui::Pos2]) {
        self.frame(vec![egui::Event::PointerMoved(path[0])]);
        self.frame(vec![button(path[0], true)]);
        for point in &path[1..] {
            let event = self.frame(vec![egui::Event::PointerMoved(*point)]);
            assert_eq!(event, ToolEvent::None);
        }
    }

    fn release(&mut self, pos: egui::Pos2) -> ToolEvent {
        self.frame(vec![button(pos, false)])
    }

    fn screen(&self, point: DVec3) -> egui::Pos2 {
        self.viewport.project(point).expect("in front of the eye")
    }
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn view<'a>(rendered: &'a Rendered, selection: &'a Selection) -> View<'a> {
    View {
        path: Path::new(FILE),
        text: &rendered.text,
        revision: 1,
        generation: 1,
        model: rendered.model.as_ref(),
        provenance: rendered.provenance.as_ref(),
        selection: Some(selection),
        second: None,
        elements: None,
    }
}

#[test]
fn a_handle_takes_the_mouse_from_the_camera() {
    let Some(mut desk) = Desk::new("cube(10);", "Move") else {
        return;
    };
    let center = DVec3::splat(5.0);
    let (origin, along) = (desk.screen(center), desk.screen(center + DVec3::X * 10.0));
    // On the arrow of X, away from the center where the three arrows meet.
    let grip = origin + (along - origin).normalized() * 50.0;
    // The perspective makes the movement of the pointer not proportional to
    // that of the object: the arrow is followed point by point.
    let from = (0..4000)
        .map(|i| f64::from(i) * 0.01)
        .find(|x| (desk.screen(center + DVec3::X * *x) - origin).length() >= 50.0)
        .expect("a point on the arrow");
    let path: Vec<_> = [0.0, 2.0, 5.0, 7.0]
        .iter()
        .map(|x| desk.screen(center + DVec3::X * (from + x)))
        .collect();
    assert!(path[0].distance(grip) < 2.0);

    desk.press_and_move(&path);
    assert!(desk.tools.can_cancel(), "the handle was not grabbed");
    assert_eq!(desk.screen(center), origin, "the camera has moved");
    let ToolEvent::Apply { change, .. } = desk.release(path[3]) else {
        panic!("nothing was done");
    };
    assert_eq!(
        apply_edits(&desk.rendered.text, &change.edits).expect("apply"),
        "translate([7, 0, 0]) cube(10);"
    );
    desk.tools.cancel();

    // A cancelled drag changes nothing, and does not go on with the camera.
    // The second way is that of Esc.
    for cancel in [Tools::cancel, Tools::cancel_drag] {
        desk.frame(Vec::new());
        desk.press_and_move(&path[..3]);
        assert!(desk.tools.can_cancel());
        cancel(&mut desk.tools);
        assert!(!desk.tools.can_cancel());
        desk.frame(vec![egui::Event::PointerMoved(path[3])]);
        assert_eq!(desk.release(path[3]), ToolEvent::None);
        assert_eq!(desk.screen(center), origin, "the camera has moved");
    }

    // Beside the handles the mouse still turns the view.
    let edge = DVec3::new(10.0, 0.0, 0.0);
    let before = desk.screen(edge);
    let corner = egui::pos2(40.0, 40.0);
    let end = corner + egui::vec2(90.0, 0.0);
    desk.press_and_move(&[corner, corner + egui::vec2(30.0, 0.0), end]);
    assert_eq!(desk.release(end), ToolEvent::None);
    assert!(desk.screen(edge).distance(before) > 10.0);
}

#[test]
fn drawing_takes_the_mouse_from_the_camera() {
    let Some(mut desk) = Desk::new("cube(10);", "Sketch") else {
        return;
    };
    let index = desk.tools.active.expect("tool");
    let mouse = |desk: &Desk| desk.tools.tools[index].mouse();
    assert_eq!(mouse(&desk), Mouse::Select);
    // Beside the cube: the ground, which is then seen from above.
    let corner = egui::pos2(20.0, 580.0);
    desk.press_and_move(&[corner]);
    assert_eq!(desk.release(corner), ToolEvent::None);
    assert_eq!(mouse(&desk), Mouse::Draw);
    let origin = desk.screen(DVec3::ZERO);
    let up = desk.screen(DVec3::Y);
    assert!((up.x - origin.x).abs() < 0.5 && up.y < origin.y);
    desk.frame(Vec::new());

    // A rectangle, from a corner to the opposite one with the button down.
    let (from, to) = (egui::pos2(300.0, 200.0), egui::pos2(500.0, 400.0));
    desk.press_and_move(&[from, egui::pos2(400.0, 300.0), to]);
    assert_eq!(desk.screen(DVec3::ZERO), origin, "the camera has moved");
    assert_eq!(desk.release(to), ToolEvent::None);
    assert_eq!(mouse(&desk), Mouse::Look);
    desk.frame(Vec::new());

    // Its arrow gives the height.
    let cached = desk.tools.cached.as_ref().expect("objects");
    let arrow = desk.tools.tools[index].handles(&cached.target(None))[0];
    assert_eq!(arrow.axis, DVec3::Z);
    let at = |desk: &Desk, height: f64| desk.screen(arrow.origin + DVec3::Z * height);
    let grip = (0..4000)
        .map(|i| f64::from(i) * 0.01)
        .find(|z| at(&desk, *z).distance(at(&desk, 0.0)) >= 50.0)
        .expect("a point on the arrow");
    let path: Vec<_> = [0.0, 1.0, 3.0, 4.0]
        .iter()
        .map(|z| at(&desk, grip + z))
        .collect();
    desk.press_and_move(&path);
    let ToolEvent::Apply { change, .. } = desk.release(path[3]) else {
        panic!("nothing was done");
    };
    let text = apply_edits(&desk.rendered.text, &change.edits).expect("apply");
    assert!(text.starts_with("cube(10);\n"), "{text}");
    assert!(text.contains("linear_extrude(4) square(["), "{text}");
}
