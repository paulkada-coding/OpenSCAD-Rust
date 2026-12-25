# D7 — Fillets and chamfers: review report

Branch `claude/mystifying-villani-752bcf`, from `main` after D4. Brief: `docs/direct-modeling.md`, D7.
The delegated session wrote the code without compiling (user's rule) and stopped on its usage limit; the main session merged it with
D5, wrote the missing tests, compiled, fixed and tested.

## What was done

- **`tools/fillet.rs`**: the **Fillet** tool (Fillet or Chamfer) on one or more edges (Shift adds others). Radius typed or dragged with an
  orange arrow; steps of 1 mm, 0.1 mm with Ctrl. The panel shows the largest radius that fits, and why an edge cannot be changed.
- **`tools/fillet/plan.rs`**: which edges, whose code, in which coordinates, limits. **`code.rs`**: the helper modules and their calls.
  **`masks.rs`**: the preview.
- Straight edges between flat faces at any angle, round edges between a flat face and a cylinder (rims, mouths and bottoms of holes,
  posts on plates), outer (material cut) and inner (material added). Three edges at the corner of a box make a part of a sphere.
- All the vertical edges of a `linear_extrude`: "Round all N vertical edges" uses `offset()` on the 2D shape, simpler code that follows the size.
- Helper modules (`fillet_edge`, `chamfer_edge`, `fillet_rim`, `chamfer_rim`, `fillet_corner`) are added once, at the end of the file, in plain OpenSCAD.
  If the file has another module with that name, ours gets a number.
- `scad-syntax`: `edit::attach_to_statement` (adds to the boolean operation that is there, or makes one), `edit::wrap_children`.

### Changes in shared files

`tools/mod.rs` (registration), `tools/math.rs` (`scale_of`), `selection.rs` (`Provenance::is_in`), `app.rs` (after `Follow::Nothing` no face or edge is
selected again, also for the other tools that use it), `tools/push_pull_tests.rs` (its test model is shared).

## Checked in the review

- It compiled as delivered. `tools/fillet/tests.rs` is new: volumes against the exact formulas at several angles, inner and outer edges, rims and holes,
  rotated, mirrored, scaled and stretched parents, copies, `offset()`, limits, dragging.
- 59 files written by the tool in those tests, compared with OpenSCAD 2026.12.22: 13 exact, 46 equivalent, 0 different. Three
  are now cases of the geometry suite (`fillet_box_corners`, `fillet_post_on_plate`, `chamfer_hole_mouth`).
- A sample of the edges of `porta_carte.scad` and `separatore.scad`, one at a time: always valid code, at most 45 ms for an edge.
- Fixed: the number of copies counted different objects made by a loop in the same place; on a short inner edge between
  leaning walls, a radius below the limit shown could give no fillet at all.

Tried with the real mouse in the window (Windows, on a box): one edge and three at a corner, the arrow, typed sizes, the limit, chamfer,
undo. Fixed after that: a dragged radius went back to 1 mm for the next edges; dark dashes near rounded corners, which were needle
triangles a millionth of a millimeter thin drawn as creases (`Mesh::feature_edges` now looks at the face beyond them). The rim of a hole was tried on 2026-12-26. Not tried yet:
"Round all N vertical edges", `porta_carte`.

## Decisions

- No keyboard shortcut: F already fits the view.
- Shapes go 0.001 mm past the faces, so that no surface lies on a face of the object.
- The edges of a plain cube, and the rims of a plain cylinder, are rounded whole, also where something else covers a part of them, and
  positions are written with the variables of the sizes (`[w, d, 0]`).
- `$fn = 64` is written only when the file sets no `$fn`, `$fa` or `$fs`. Rims take the number of sides of the object.
- The size stays for the next edges, like the last shape chosen.

## Known limits

- Edges between curved surfaces, cones, and arcs divided into uneven parts (rounded outlines, letters): not available, the panel says so.
- Positions of other shapes are numbers: they do not follow later changes of size. The panel says so.
- Where rounded edges meet without a spherical corner, the roundings simply cross.
- Edges between two separate top-level objects can be filled (inner ones) but not cut: combine the objects first.
- At the end of a very sharp corner (a few degrees), the cut goes far along the other face.
- Faces that are split by tiny steps (a strip of 0.02 mm) limit the radius to their width.

## For the user to try

1. New file, **Insert → Cube**, then **Fillet**. Click a vertical edge, drag the orange arrow, release.
2. Ctrl+Z, then select three edges of the same corner with Shift and round them together: the corner is a part of a sphere.
3. Put a cylinder on a box (**Combine → Union**) and round the circle where they meet: material is added.
4. Make a hole and choose **Chamfer** on its mouth: a countersink.
5. On a `linear_extrude`, select a vertical edge and tick **Round all N vertical edges**: the code gets an `offset()`.
6. Type a radius that is too large: the panel shows the limit and the button is off.
