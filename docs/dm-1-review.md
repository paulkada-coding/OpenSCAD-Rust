# D1 — Face and edge selection: review report

Branch `claude/dm-1-selection-6de78c` (worktree branch, not renamed), 2026-12-25. Brief: `docs/direct-modeling.md`, D1.

**Nothing was compiled or run** (rule of these sessions): only `cargo fmt --all`. Tests are written but have never
been executed; the numbers they expect were worked out by hand.

## What was done

| Crate | Change |
|---|---|
| `geometry` | `topology`: `Topology::new(mesh, labels)` with faces (`Plane`, `Cylinder`, `Other`) and edges (`Line`, `Circle`, `Other`). `pick`: `MeshIndex` (hierarchy over the triangles, same hits as `Mesh::raycast`), `EdgeIndex` (nearest visible edge), `PickRay` |
| `render` | `LayerKind::Hover`, `Scene::set_hover`, `set_selection_lines`, `project`, `set_pixels_per_point`; `vs_thick` in `scene.wgsl`: instanced rectangles, no storage buffers (WebGL 2) |
| `viewer` | `Viewport::ui` returns `ViewportResponse { click, hover, shift }`; `Viewport::project` (world → screen, for D4) |
| `app` | `elements.rs`: modes, picking, highlights, measures, panel. `app.rs`: dispatching only. `Provenance::triangle_labels` |

`web-viewer` ignores the result of `Viewport::ui`, so it needed no change. `mesher` and `scad-syntax` are untouched.
No new dependency.

### How faces are found

1. Coplanar triangles are joined into facets, starting from the largest (the most accurate planes).
2. Cylinders: from two neighboring facets of the same width, the circle through their three lines is
   grown over every facet *inscribed* in it. A flat face tangent to a rounding sticks out of the circle, so it stays
   separate whatever the angle. The result is checked again with a much stricter tolerance.
3. Slices of a torus or a sphere also look like short cylinders: they are recognized because they continue smoothly
   at both ends into slices of similar length, and are left to step 4.
4. The remaining smooth facets of similar size are one `Other` face; facets much wider than their neighbors are flat.

All tolerances are constants at the top of `topology.rs`.

## Check first

- **`cargo test -p geometry`**, then `-p app elements`: the riskiest part is `Curved` in `topology.rs`.
  If expected counts are off, the constants `ARC_TOLERANCES`, `FINAL_ARC_TOLERANCE`, `ALIKE_WIDTHS` are the first to look at.
- `cargo test -p render --test selection`: thick lines (`vs_thick` was never validated by naga) and the hover color.
- Speed: `cargo test --release -p geometry -- --ignored --nocapture`
  (500,000 triangles, must stay under 4 ms per move). It was not measured. It covers picking, not the upload of the highlight.
- Clippy, also for wasm32 on `geometry`, `render`, `viewer`, `web-viewer`.

## Decisions

- "Smooth" is under 25°, the angle at which the viewer already draws outlines. A cylinder with fewer than 15 sides is a
  prism with flat sides.
- The analysis runs in a background thread, on a copy of the mesh, only when the Face or Edge mode is first used for
  a model. The Code mode computes nothing new and still uses `Mesh::raycast`.
- In the Face and Edge modes a click also shows the code in the editor; moving the editor's cursor does not change the
  selection.
- Angles between two elements are 0-90°, regardless of the direction of the normals. The distance between flat faces is
  given only when they are parallel.
- `.off` files can be opened in the app: the brief asks for them, and only the file filter was missing.

## Known limits

- The face or edge selection is lost when the model is computed again (also by a Customizer slider). D4 needs to
  carry it over.
- Faces are split by `triangle_sources`: copies made by a `for` share a label, so touching copies are merged until D2's
  instances are used (`Elements::prepare` takes any slice of labels).
- Ellipses, cones and arcs of different radius joined smoothly are `Other`, without a radius. Curved faces of
  fewer than 5 facets that are not cylinders stay separate flat faces.
- Small round holes with OpenSCAD's default `$fn` have few sides, and are therefore flat faces and straight edges.
- Lengths of circles are those of the drawn polygon.
- Highlighting a face of hundreds of thousands of triangles uploads them when the mouse enters it: that single
  move can take longer than 4 ms.
- If the analysis ever panicked, the panel would keep saying "Finding the faces and edges of the model…".

## For the user to try

1. Open a model. Above the 3D view choose **Code**, **Face** or **Edge** (or press 1, 2, 3 after clicking the view).
2. Code: everything as before.
3. Face: move the mouse, the face under it lights up; click, and the panel shows its measures and its code. Check that
   the faces are the ones you expect, above all near roundings.
4. Edge: the same, a few points from an edge. Hidden edges must not be picked.
5. Shift+click a second face or edge: distance and angle. Esc clears.
6. The same with an STL or 3MF file (no code in the panel).
