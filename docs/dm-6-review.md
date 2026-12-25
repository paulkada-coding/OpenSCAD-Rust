# D6 — 2D shapes and extrusion: review report

Branch `claude/peaceful-volhard-fa0a9d`, from `main` after D7. Brief: `docs/direct-modeling.md`, D6.
**Nothing was compiled or run** (user's rule): only `cargo fmt --all`. The work is in three parts, each with its own commits.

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
