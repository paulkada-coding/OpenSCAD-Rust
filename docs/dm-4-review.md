# D4 — Object tools: review report

Branch `claude/gracious-swanson-2dac0b`, from `main` after D1-D3. **Nothing was compiled or run** in
this session: only `cargo fmt --all`. The commits are divided by topic; only the last one is meant to compile.

## What was done

- **`crates/app/src/tools/`**: the `Tool` trait and the engine that runs the tools (`mod.rs`), the selected object with its
  copies and coordinates (`object.rs`), the handles (`gizmo.rs`), the conversion from the axes of the model to those of
  the code (`math.rs`), and a module per tool: `insert`, `move_tool`, `rotate`, `scale`, `mirror`, `duplicate`, `combine`,
  `delete`.
- **Which code is changed**: with a tool in use, a click selects the whole object, and a second click on it goes one
  step inside. A line chosen in the panel or with the cursor is kept. Shift+click selects the second object to combine.
- **Preview**: the highlighted triangles move with the drag, with a box around them, so that holes are visible too. The
  preview is computed from the transformation that will be written, not from the mouse.
- **Copies**: when the code makes several, a question says how many will change. It is asked once per object, until its
  code is changed in another way.
- **Undo** (`history.rs`): one history for typing, Customizer and tools, instead of the one of egui's text field, which
  joined quick actions in one step and needed the focus. Ctrl+Z, Ctrl+Y, Ctrl+Shift+Z, and the new Edit menu.
- **The selection is kept** after any change of the code (tools, typing, undo), including faces and edges (D1), found
  again by kind, position and direction on the same object.
- **File → New…** (Ctrl+N) creates an empty `.scad` file.

Changes outside `app`, all small:

| Crate | Change |
|---|---|
| `geometry`, `mesher` | `Occurrence`: every evaluation of a statement, with the coordinates it was evaluated in. The instances of D2 only have the placement of the primitive, not of the calls around it |
| `scad-syntax` | `edit::{nested_calls, statement_around, statement_after, last_statement, text_change}`: they find code, and change nothing |
| `viewer` | `Viewport::ray_at` (was private) and `rect` |

Meshes, exports and expected files should not change.

## How to add a tool (D5, D6, D7)

1. Write `crates/app/src/tools/<name>.rs` with a type that implements `Tool`. Only `label`, `hint` and `edit` are mandatory.
2. Add `mod <name>;` and a line in `all()`, both in `tools/mod.rs`. The toolbar, the panel, the shortcut, the copies question,
   undo and the selection follow from there.

`edit` returns a `Change`: the edits from `scad_syntax::edit`, what to select afterwards (`Follow`), how many copies change
and a sentence for the status bar. An error is shown to the user. No edits means that there is nothing to do.

For D5 and D7, added after the review on top of the delivery:

- `Target::elements` (`elements::Picked`): the selected faces or edges with their mesh and topology. A tool that works on them returns
  `PickMode::Face` or `Edge` from `pick_mode()`, and how many can be selected with Shift from `most_elements()`. Its `availability()` should
  return `Ok` when nothing is selected yet, and the panel say what to click: otherwise the tool cannot be chosen from the toolbar.
- `Preview::Mesh`: any mesh, shown in place of the blue highlight, which is put back afterwards.
- Remove the three `#[allow(dead_code, …)]` in `tools/mod.rs` and `elements.rs` once they are used.
- While the faces or edges of a new model are being found again, the tools are `Blocked::Busy`.
- `PickMode::Code` alone has the "whole object" selection rule (`ViewerApp::pick`).

## Checked in the review

It compiled as delivered, and every test passed. Added in the review: `a_handle_takes_the_mouse_from_the_camera`, which drives the
viewport and the handles with a simulated mouse on the GPU (point 2 below). Tried with the real mouse: inserting a cylinder, undo, the
handles of Move on the screen. Their drags, and those of the other tools, were tried on 2026-12-26. Undo with the focus in the code (point 3) is still to be tried.

## Not verified in the milestone session

1. **It may not compile at once**: over 4,000 new lines, tests included. Suspects: borrows in `ViewerApp::apply_result` and in the closures
   of `ViewerApp::ui`, lifetimes of `DragValue` in `axis_fields`, unused items (the crate is a binary).
2. **The handles against the camera**: `Gizmo::ui` registers an area over the viewport only when the mouse is on a handle, and
   relies on egui giving the mouse to the widget added last. If the view turns while a handle is dragged, look there.
3. **Undo with the focus in the code**: the shortcuts are consumed before the text field sees them (`handle_shortcuts`).
4. `tools/tests.rs` runs every tool on six objects inside seven parents (and two that stretch). A failure in one combination is
   probably a wrong expectation about the text or about overlapping solids; if a whole tool or parent fails, look at
   `math.rs` and `Object::new`.
5. Face and edge selection after a change (`Elements::recover`): the rule "nearest of the same kind and direction" can choose a
   neighbour when the shape changes a lot.

## Decisions

- Every tool change stays unsaved in the editor, like typing. Ctrl+S saves.
- Handles: arrows for Move and Duplicate, rings for Rotate, boxes for Scale and Mirror (a click mirrors). Steps: 1 mm (0.1 with
  Ctrl), 15° (1°), factor 0.1 (0.01).
- A rotation or mirroring turns around the **origin of the object**, i.e. after the `translate` at the start of its code, not its
  center: `translate(…) rotate(…) cube(…)` is what a person would write.
- Scale always follows the object's own axes. Along other axes it would need `multmatrix`.
- Inside something stretched (`scale([1, 2, 1])`), Rotate and Mirror work only around the object's own axes, and say so.
- With several copies turned differently, the clicked one moves as asked and the others follow their own coordinates.
- Delete acts at once on what is highlighted; undo brings it back.
- Keys: M, R, S, D, Delete. Esc cancels the drag, then clears the selection, then leaves the tool.

## Known limits

- Insert has no preview, and always adds at the end of the file.
- Combine needs two objects written in the same block of code.
- 2D results cannot be selected, so the tools do not work on them.
- Changes are disabled while the code is evaluated and while it has errors.
- An object completely hidden inside another cannot be clicked: choose it from the code.

## For the user to try

*Building a small box with a hole starting from an empty file, only with the mouse.*

1. File → New…, choose a name. **Insert** → Cube → Insert.
2. **Insert** → Cylinder → Insert. It is selected (blue): press **M** and drag the arrows until it goes through the cube.
3. Drag again holding Ctrl (steps of 0.1 mm). During a drag press Esc: the object goes back.
4. Click the cube, Shift+click the cylinder, **Combine** → Difference. The hole appears.
5. Press **M**, click the inside of the hole until only the hole is blue. Move it.
6. Ctrl+Z several times, with the mouse in the 3D view: one action at a time. Ctrl+Y brings them back.
7. Try **Rotate**, **Scale**, **Mirror** and **Duplicate**, also on your own models, and look at the code they write.
8. On a model with a `for` or a module used several times: select one copy, and check the question about the number of copies.
9. Select a face (key 2), change a number in the code: the same face stays selected.
