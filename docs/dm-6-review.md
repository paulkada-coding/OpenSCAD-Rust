# D6 — 2D shapes and extrusion: review report

Branch `claude/peaceful-volhard-fa0a9d`, from `main` after D7. Brief: `docs/direct-modeling.md`, D6.
The three parts were written without compiling, then compiled and tested at the user's request. Only an unused import and one
clippy lint had to be fixed. Verified: 441 tests, clippy (also wasm32), text 239/239, params 17/17, geometry 121 cases (45 exact,
76 equivalent, 0 failed). **Tried in the window on 2026-12-26** (rectangle, circle, cut through all, Edit drawing); polygons, sloping faces and 2D files not yet. Read again and merged by the main session, which
only changed the sign of the diameter (Ø is in the font of the app, ⌀ is not).

## Part 1 — Draw and extrude: the Sketch tool (key K)

- **`tools/sketch.rs`**: the steps (plane, drawing, height), the panel, the code. **`sketch/sheet.rs`**: the plane and what the mouse snaps to.
  **`sketch/shape.rs`**: rectangle, circle, polygon. **`sketch/paint.rs`**: grid, drawing, dimensions, painted with egui over the view.
- Click a flat face, or beside the model (or the button in the panel) for the ground. The camera turns to face the plane.
- Points: two clicks, or press, drag and release. A polygon is closed by clicking its first point. While drawing the left button does not orbit;
  the right one pans, the wheel zooms.
- Typed dimensions: the size of the shape being drawn, then all its numbers once it is finished.
- Height with the arrow or typed; "Cut through all" goes 1 mm past the other side of the object.
- Esc: height → drawing → one point at a time → plane → tool. A cancelled drag of the arrow keeps the drawing.
- After a piece is added the same face stays selected, so the next hole can be drawn at once, without the view turning again.

## Part 2 — 2D results have their code; the Extrude tool (key E)

- **`mesher/src/flat.rs`** (new), `eval.rs`, `lib.rs`: `triangle_sources`, `triangle_instances` and the related lists are filled for 2D results too.
  Clipper does not follow objects through its operations, so every 2D object keeps its own region and each triangle of the fill goes to the
  smallest object that has its center. Meshes, outlines and messages are computed as before.
- `offset()`, `hull()`, `minkowski()`, `fill()`, `projection()` replace the objects they are made from, like `hull()` does in 3D.
- 2D shapes inside extrusions are not instances (the lists of 3D results stay as they were). They are in a new list, `RenderOutput::drawings`, with
  their numbers: part 3 uses it.
- **App**: 2D results can be clicked, highlighted and selected from the cursor in the editor; `color()` now shows on them. Move, Rotate, Mirror,
  Scale, Duplicate, Combine and Delete work on them, and refuse what would leave the plane. They still cannot be exported.
- **`tools/extrude.rs`**: height with the arrow (downwards too) or typed, or a turn around the axis with `rotate_extrude()`.
  All the statements of the drawing are extruded: OpenSCAD keeps only 2D or only 3D, so a part alone would hide the rest or be hidden.
- `scad_syntax::edit::wrap_in_calls` (new) writes the calls around a statement.
- Insert and Sketch refuse a 2D model, for the same reason.

## Part 3 — Changing a drawing: the Edit drawing tool (key G)

- **`tools/drawing.rs`**: lists the `square()`, `circle()` and `polygon()` of the open file under the selected object, on their own or inside
  an extrusion, and changes the numbers of the chosen one. Its outline is painted over the view.
- Squares have an arrow per side (the opposite one stays, moving the shape when needed), circles one for the radius, polygons a handle per point
  that moves freely in the plane. All the numbers can be typed.
- Inside `linear_extrude()` the shape is at the base (in the middle with `center = true`); inside `rotate_extrude()` it stands where the turn begins.
- `scad_syntax::edit::find_points` / `change_points` (new) read and change the literal numbers of a list of points, in the call or in a variable.
- `gizmo.rs`: new `HandleKind::Point`, and `Drag::moved`. `describe_size` and `check_value` of push/pull are now shared.
- Refused, with the reason: shapes under `resize()`, points made by formulas, numbers replaced by the Customizer, code of other files.

## Shared files changed

`tools/mod.rs`, `app.rs`, `selection.rs`, `tools/{object,math,gizmo,outline,push_pull,fillet,duplicate,insert}.rs`, `render/src/camera.rs`,
`viewer/src/lib.rs`, `geometry/src/instance.rs`, `mesher/src/{lib,eval}.rs`, `scad-syntax/src/edit.rs` and its `argument`, `attach`, `statement` modules.
The new `Tool` functions have defaults: the other tools did not have to change for them.

## Decisions

- A sketched piece is written at the top-level statement of the object, in the coordinates of the model; on the ground it is a new object.
- Drawn points snap to corners and edges first, then to a grid of 1 mm (0.1 with Ctrl).
- Cuts and additions overlap the object by 0.01 mm. Polygons that cross themselves are refused.
- When two shapes of a 2D drawing overlap, the smaller one gets the triangle.

## Most likely to fail

1. The mouse: the change between drawing and orbiting, the turn of the camera and the new point handles are tested only in part.
2. What is painted over the view (grid, dimensions, outlines) and the panels: no test looks at them.

## Known limits

- On a 2D result the triangles do not follow the borders between united shapes that overlap: clicks and highlight are approximate there.
- A 2D hole cannot be clicked. It can be chosen in the list of Edit drawing, or from the code.
- Points cannot be added to or removed from a polygon. Moving one does not check that the sides do not cross.
- With `twist` or `scale`, only the base of the extrusion matches the painted outline.
- A width and a height given by the same variable can only change one at a time.
- Edit drawing shows only the outline while dragging: the solid changes when the button is released.
- No constraints between the parts of a drawing, as decided in the brief. No arcs or curves.

## To try by hand

1. File → New, Sketch (K), click beside the model, draw a rectangle, type 80 × 50, height 4: a plate.
2. With its top selected, draw a rectangle and two circles inside it, each with "Cut through all".
3. Draw a polygon on a side of the plate and pull it outwards. Undo and redo everything.
4. Do the same on a sloping face, and on an object inside a `rotate()`.
5. Select the plate, Edit drawing (G): move its sides, then change the diameter of a hole.
6. Open a file with only `polygon([[0, 0], [30, 0], [30, 20], [0, 10]]);`: move a point (G), then extrude it (E). Undo, move it to one side of
   the Y axis and turn it around the axis.
7. Check that Esc goes back one step at a time, and that Ctrl makes smaller steps.
