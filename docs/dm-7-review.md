# D7 (fillets and chamfers): hand-over, NOT FINISHED

The session stopped on its usage limit. The code is written but was **never compiled, run or
tested** (rule for delegated sessions), and its last three files were not reread.

## Done

- `scad-syntax/src/edit/attach.rs`: `attach_to_statement` (adds children to a boolean, or wraps the
  statement in one) and `wrap_children` (puts `offset(...)` before the child of a call).
- `app/src/tools/fillet/plan.rs`: which edges, whose code, limits. `code.rs`: helper modules and
  calls. `masks.rs`: preview. `fillet.rs`: the tool (panel, arrow, drag, edit).
- Shared files touched: `tools/mod.rs` (registration, `Target::view`), `tools/tests.rs`
  (`view: None`), `tools/math.rs` (`scale_of`), `selection.rs` (`Provenance::is_in`), `app.rs`
  (after `Follow::Nothing` no face or edge is selected again; this also affects the other tools
  that use it), `scad-syntax/src/edit.rs`, `edit/statement.rs` (visibility).

## Left to do

1. Reread `code.rs`, `masks.rs`, `fillet.rs` against `plan.rs`; compile, clippy, fix.
2. `tools/fillet/tests.rs` does not exist. Needed: removed and added volumes against exact formulas,
   outer and inner edges at 90 degrees and other angles, rims and holes, rotated, scaled and mirrored
   parents, copies, `offset()`, drag and click, clean solids.
   Section area: fillet `r^2 (tan(b/2) - n/2 sin(b/n))`, chamfer `size^2 sin(b)/2`, `b` = angle between
   the normals, `n` = steps of the arc.
3. Tests of `attach_to_statement` and `wrap_children` in `scad-syntax/src/edit/edit_tests.rs`.
4. Remove `allow(dead_code)` on `elements::Picked` if clippy agrees.
5. Compare the generated code with OpenSCAD, then complete this report and the user's checklist.

There are unit tests only inside `plan.rs`, `code.rs` and `masks.rs`; none has been run.

## Decisions

- No keyboard shortcut: F already fits the view.
- Shapes go 0.001 mm past the faces, so that no surface lies on a face of the object.
- An inner edge uses the same shape, added instead of cut.
- A helper whose name the file uses for something else gets `_2`, `_3`, ...
- `$fn = 64` is written only in files that never set `$fn`, `$fa` or `$fs`; rims repeat the sides of
  the object.

## Most likely to fail

- Compile errors where the four new files meet.
- The helper modules: signs for inner edges, matching facets on rims, the sphere at corners.
- Finding the statement an edge belongs to, when it is between two objects.

## Known limits

- Cones and other curved surfaces, and uneven arcs, are refused.
- Corners other than three edges of a box are not mitred; the box corner is round only when its
  three edges are done together.
- Positions written as numbers do not follow later changes of size (the panel says so).
- Module names of `include`d libraries are not checked.
