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
