# Direct modeling — roadmap and milestone briefs

Milestone 8 of `CLAUDE.md`, split into milestones that can each be given to a separate session.
Every brief is self-contained together with "Common rules" below. Written on 2026-12-25, on top of
v0.3.0 (`main`, commit `1ddd941`).

**Goal.** The user models with the mouse (select a face, pull it, move an object, round an edge) and
the app writes readable OpenSCAD code. The `.scad` file stays the project: there is no hidden model
next to it, and anything made with the mouse can be edited by hand afterwards.

## Overview

| # | Milestone | Crates | Needs | Size | The user can try it |
|---|---|---|---|---|---|
| D1 | Face and edge selection, with measures | `geometry`, `render`, `viewer`, `app` | — | L | yes |
| D2 | Knowing *which* object was hit (instance, placement, shape) | `geometry`, `mesher` | — | M | no (engine) |
| D3 | Code editing library | `scad-syntax` | — | M | no (engine) |
| D4 | Object tools: move, rotate, scale, mirror, duplicate, combine, insert | `app`, `viewer` | D1 D2 D3 | L | yes |
| D5 | Push/pull a face | `app` (+ `geometry`) | D4 | L | yes |
| D6 | 2D shapes: draw on a face, extrude, cut | `mesher`, `app`, `viewer` | D5 | L | yes |
| D7 | Fillets and chamfers | `app`, `scad-syntax` | D4 | M | yes |

```
wave 1:  D1 ─┐
         D2 ─┼─> wave 2:  D4 ─┬─> wave 3:  D5 ───> wave 4:  D6
         D3 ─┘                └──────────  D7
```

- The three milestones of wave 1 touch different crates and can run at the same time. So can D5 and D7,
  since each tool lives in its own module (see D4).
- A wave starts only when the previous one has been reviewed and merged into `main`.
- The user tries the app after D1, D4, D5, D6 and D7. Good moments for a release: after D4 and at the end.

## Common rules

Read first: `CLAUDE.md`, section 0 of `docs/next-steps.md` (project rules, mandatory checks), this file.
Then:

- **Own branch and worktree**, named `dm-<number>-<topic>` (e.g. `dm-1-selection`), from the current
  `main`. Small commits. Do not push, do not merge, do not change the version number.
- **Stay within the crates of the milestone.** If another crate needs a change, keep it minimal and name it
  in the review report.
- **The engine does not depend on the UI**, no `unsafe` outside `crates/manifold`, never read OpenSCAD's
  source. `geometry`, `render`, `viewer` and `scad-syntax` must keep building for wasm32
  (`docs/web.md`; the CI command is in `.github/workflows/ci.yml`). `web-viewer` also uses `Viewport::ui`.
- **The expected files do not change.** For the reviewer: text 239/239, params 17/17, geometry 118 cases with 45 exact, 73
  equivalent, 0 failed. Meshes and exported files must stay identical: these features only read them.
- **Code is only written through D3's functions**, never with string manipulation in the UI. A result that
  does not parse is never applied. One user action is one undo step.
- **Only the file open in the editor is edited.** Code of included files and libraries is never touched: the
  tools act on the call in the open file instead, or explain why they cannot.
- **No builds, no tests, no benchmarks in the milestone sessions** (user's decision, 2026-12-25: they slow the PC
  down). Do not run `cargo build`, `check`, `clippy`, `test`, `run`, `doc`, the `compat-runner`, the app or
  OpenSCAD, nor a tool that starts them (rust-analyzer). Only `cargo fmt --all` is fine. This replaces the
  "mandatory checks" of `docs/next-steps.md`: the reviewing session compiles, runs every check, fixes what comes
  out and merges. So write the tests anyway, reread the code for types, borrows, imports and lints, look up the
  APIs of the dependencies in `~/.cargo/registry/src` instead of guessing, and add no new dependency.
- **Delivery**: `docs/dm-<number>-review.md` with what was done, what could not be verified without compiling,
  decisions taken, known limits, and a short checklist for the user when there is something to try.

### Product decisions

Defaults chosen here, to be confirmed by the user before the milestone that needs them:

| Decision | Default | Needed by |
|---|---|---|
| The dragged size is a variable (`cube([width, 20, 10])`) | Change the variable's value, and say what else uses it | D5 |
| The size is an expression (`width - 2 * wall`) | Append the difference: `width - 2 * wall + 5` | D5 |
| The code is repeated (loop, or module called several times) | Say how many copies will change, and ask before the first edit | D4 |
| Dragging step | 1 mm; 0.1 mm with Ctrl; a number can always be typed | D4 |
| Fillet code | Plain OpenSCAD, small helper modules added to the file; no dependency on BOSL2 | D7 |

---

## D1 — Face and edge selection

**Outcome.** A selector above the viewport: **Code** (today's behavior, still the default), **Face**, **Edge**.
What is under the mouse lights up; a click selects it and shows its measures. Nothing is written to files.

**Today.** `Viewport::ui` (`crates/viewer`) returns a `PickRay` on click; `ViewerApp::pick`
(`crates/app/src/app.rs`) calls `Mesh::raycast`, which tests every triangle; `Provenance` turns the triangle
into code. `Mesh::feature_edges(25°)` gives the drawn edges as loose segments.

**Work.**
1. `geometry`, new module `topology`: built once per mesh, it groups triangles into faces and segments into
   edges.
   - `Topology::new(mesh, labels)`: `labels` is an optional number per triangle; faces never span two
     labels (today the app passes `triangle_sources`, after D2 the instance).
   - Each face has a kind: `Plane { origin, normal }`, `Cylinder { origin, axis, radius }` or `Other`.
     Each edge: `Line`, `Circle { center, axis, radius }` or `Other`, with its points in order and the faces
     on its two sides.
   - Faces: first join coplanar triangles, then join strips of a curved surface. **The hard part:** a flat
     face that continues smoothly into a rounding must stay separate from it, although the angle between them
     is small.
   - Tolerances relative to the size of the model, stated in one place.
2. Fast ray casting (a bounding volume hierarchy in `geometry`), because the mouse is followed continuously.
   `Mesh::raycast` must give the same hits.
3. Edge picking: the nearest visible edge within about 6 points on screen; hidden edges are not picked.
4. `render`/`viewer`: a second, lighter highlight for what is under the mouse, thick highlighted lines for
   edges, `Viewport::ui` also reporting the pointer when it only moves, and a world → screen projection
   (used by D4). Respect the WebGL 2 limits.
5. `app`: selector (keys 1, 2, 3 when no text field has the focus), panel with the measures. Face: kind, area,
   size or radius, normal. Edge: kind, length, radius or diameter. Shift+click on a second element: distance
   and angle. Esc clears. In Face and Edge modes the panel still shows the line of code.
   Works for STL, OFF and 3MF files too, without the code part.

**Tests.** Cube (6 faces, 12 edges), cylinder with `$fn` 8, 32 and 100, cube with a drilled hole, box rounded
with `hull()` and with `offset()` + `linear_extrude` (flat faces separate from the roundings), two flush cubes,
`examples/porta_carte.scad`. Following the mouse must stay under 4 ms per move on 500,000 triangles in release.

**The user tries.** Their own models, checking that the faces and edges found are the ones they expect.

## D2 — Which object was hit

**Outcome.** For each triangle the engine tells not only the code, but which copy of the object it belongs to,
where that copy is and what shape it is. No visible change.

**Today.** `RenderOutput` has `triangle_sources`, `sources` and `source_paths`. `Evaluator::source_id`
(`crates/mesher/src/eval.rs`) merges entries with the same chain of calls and color, so **all the iterations of
a `for` are one entry**, and the placement (`Evaluator::world`) is not kept.

**Work.**
1. Add to `RenderOutput` a list of instances and one index per triangle. Each instance has: its entry in
   `sources`; its placement as a matrix; its shape (cube with size and center, cylinder with h, r1, r2 and
   center, sphere, linear extrusion with height and direction, rotational extrusion, or other); whether
   it is subtracted from the model (second and later children of `difference()`, taking nesting into account).
2. Keep `triangle_sources`, `sources` and `source_paths` exactly as they are: colors and the app use them.
3. Placement subtleties: `resize()` changes the size after the fact; `hull()`, `minkowski()`, `projection()`
   and `render()` replace or hide their children's shape. When the original shape no longer describes the
   triangles, the instance must say "other" rather than something wrong.
4. A helper in `geometry` that, given an instance and a point with its normal, says which side of the shape it
   is (top, bottom, side, +X…), in the shape's own coordinates. D5 needs it.
5. Planar results stay untraced (D6 handles them), but do not make that harder.

**Tests.** Same cube in a loop, in a module called twice, under nested transformations, with mirror and
non-uniform scale; holes, holes within holes; every shape and side; `resize`, `hull`, `minkowski`. The time
to build `porta_carte` and a BOSL2 example must not change noticeably.

## D3 — Code editing library

**Outcome.** Functions that change OpenSCAD code the way a careful person would, keeping comments,
indentation and line endings. No visible change.

**Today.** `scad_syntax::edit` replaces the value of top-level assignments. The syntax tree is lossless
(`rowan`), and `SourceRef` gives the byte range of every instantiated statement.

**Work.** Each function takes the text and a byte range, and returns a list of replacements, so that several can be
combined, checked by parsing once, and applied as one step.
1. **Wrap** a statement: `translate([…])`, `rotate`, `scale`, `mirror`, `color`, or `difference() { … }`. If the
   statement is already directly under a `translate` with literal numbers, update it instead of nesting another.
2. **Combine** several statements of the same block into `union`/`difference`/`intersection`.
   **Insert** a statement after another one or at the end of the file. **Duplicate** and **remove** a statement.
   Turn one into a linear or circular pattern (`for`).
3. **Find an argument** of a call: positional or named, or one element of a vector argument (`size` of a cube,
   also as `cube(10)`), and say what it is: a literal, a variable (where it is defined, how many times it is
   used, whether it is a Customizer parameter), an expression, or missing.
4. **Change an argument** according to that answer: replace the literal, change the variable's definition,
   append `+ n` to an expression (with parentheses when needed; a second change updates the same `+ n`), add the
   missing argument. Diameter and radius (`d`, `d1`, `r`) are handled correctly.
5. **Add a helper module** once, if the file does not already have it.
6. Numbers written like a person would: `12.5`, not `12.499999999999998`.

Refuse, with a clear reason, whatever cannot be done safely (syntax errors, range that is not a statement).
Modifier characters (`#`, `%`, `!`, `*`) and trailing comments stay with their statement.

**Tests.** Many small before/after cases, CRLF files, comments in awkward places, `if`/`for`/`let` without
braces, `insta` snapshots; a property test on the files of `tests/compat` that wrapping any statement gives
code that parses, and that applying the opposite change gives the original text back.

---

## D4 — Object tools

**Outcome.** Select an object, then move, rotate, scale or mirror it with handles in the 3D view or by typing
numbers; duplicate it; combine two objects; insert a cube, cylinder or sphere; delete.

**Work.**
1. **Structure for all the tools**: `crates/app/src/tools/`, one module per tool behind a common trait (when it
   is available for a selection, its panel, its handles, its preview, the edit it produces). `app.rs` is
   already 1,500 lines: only the dispatching goes there. D5, D6 and D7 add a module each.
2. **Which code is edited**: the chain of calls in the panel decides, as in the Code mode. Default: the whole
   object as seen from the open file. When the code produces several copies (D2), apply the product decision.
3. **Handles**: arrows, rings and boxes painted with egui over the view, using D1's projection. They are drawn
   at a constant size and take precedence over orbiting. Steps as in the product decisions. World axes, or the
   object's own.
4. **Preview while dragging**: move only the highlighted triangles; the code changes when the button is
   released. Esc cancels.
5. **Undo and redo** (Ctrl+Z, Ctrl+Y, Edit menu) also with the focus on the 3D view. Today undo belongs to the
   editor's text field: check that `Editor::set_text` really creates a step.
6. The selection stays on the object after the code has changed. `Provenance::carry_over` only works with
   unchanged code: map it through the edit.
7. Not available, with the reason shown: read-only files, code with errors, evaluation in progress or out of
   date, mesh files.

**Tests.** From a selection and a movement to the new text, then evaluated again: the object must be where the
preview showed it, also inside rotated and scaled parents. Undo gives back the exact text.

**The user tries.** Building a small box with a hole starting from an empty file, only with the mouse.

## D5 — Push/pull a face

**Outcome.** Select a flat face, drag its arrow (or type a distance), and the solid grows or shrinks.

**Work.** The first rule that applies is used:
1. **The face belongs to a shape with a size** (D2 tells the side, D3 changes the argument): cube sides; top and
   bottom of cylinders and linear extrusions; side of a cylinder (radius). When the pulled side is the one at the
   origin, the object is also moved so that the opposite side stays still; `center = true` is respected. In a
   hole (subtracted shape) the direction is reversed: pulling the bottom of a hole makes it less deep.
2. **Any other flat face**: a new piece is added, `linear_extrude` of the face's outline placed on it with
   `multmatrix`, or `translate`/`rotate` when the face is aligned with the axes: `union` when
   pulling, `difference` when pushing. The outline is written with rounded numbers, holes included. A tiny
   overlap avoids leaving a seam.
3. Otherwise the tool says why it is not available.

The panel tells in advance what will change (`height = 20 → 25, also used by lid()`), and offers "Add a new
piece instead" when rule 1 applies. The preview moves the face; the exact result comes on release.

**Tests.** All sides of all shapes, with and without `center`, rotated, scaled, inside holes; sizes given as
literals, variables and expressions. After every change the face must be exactly where it was dragged to, and the
opposite one must not have moved.

**The user tries.** `porta_carte.scad`: making it taller by dragging, and checking the variable changed.

## D6 — 2D shapes and extrusion

**Outcome.** Pick a flat face (or the ground), draw a rectangle, a circle or a polygon on it, then extrude it
outward or cut it inward. Existing 2D shapes can be selected and extruded or revolved.

**Work.**
1. `mesher`: trace the outlines of planar results back to their code, which is missing today
   (`RenderOutput::triangle_sources` is empty for 2D), including 2D shapes inside an extrusion.
2. Drawing on a plane: the camera turns to face it, with grid, snapping (grid, corners, midpoints and centers of
   existing edges) and dimensions that can be typed. The code is `square`, `circle` or `polygon` placed on the plane.
3. Extrude or cut with D5's arrow: `linear_extrude`, in `union` or `difference` with the object; "through all"
   for cuts. `rotate_extrude` for a profile and an axis.
4. Editing an existing drawing: move the points of a `polygon` with literal coordinates, change size and radius
   as in D5.

Not included: geometric constraints (parallel, tangent…). Dimensions are linked by using variables.

**Tests.** Drawings on the six sides of a cube and on a sloping face give solids on the right side with the
right volume; code round trips for every shape.

**The user tries.** A plate with rectangular and round holes, drawn from scratch.

## D7 — Fillets and chamfers

**Outcome.** Select one or more edges, choose "Fillet" or "Chamfer", drag or type the radius.

**Work.**
1. **Straight edges between flat faces**, at any angle: a mask along the edge, subtracted on outer edges and
   added on inner ones. **Circular edges** between a flat face and a cylinder (rim of a cylinder, edge of
   a hole): a revolved mask.
2. Three outer edges meeting at a corner of a box: a spherical corner. Other corners: masks simply meet, as
   stated in the panel.
3. Special case: all the vertical edges of a `linear_extrude` are rounded with `offset(r)` on its 2D shape, which
   gives simpler code. Offer it when it applies.
4. Code: `difference() { object; fillet_edge(p1, p2, …); }`, with the helper modules added once to the
   file (D3). They must be readable, documented in one line each, and use `$fn` like the rest of the model.
5. Limits shown in the panel: radius too large for the adjacent faces; edges between curved surfaces are not
   supported (they would need another kind of kernel, see `docs/next-steps.md` §3.7).
6. Known weakness, to state in the panel: positions are written as numbers, so a fillet does not follow the
   object if its sizes change later. For a plain `cube` or `cylinder`, write the positions from the
   same variables whenever possible.

**Tests.** Volume removed or added against the exact formula, for outer and inner edges at 90° and other angles;
rims and holes; clean solids (no zero-thickness faces); same result in OpenSCAD.

**The user tries.** Rounding the edges of a box and the rim of a hole, then printing or slicing it.
