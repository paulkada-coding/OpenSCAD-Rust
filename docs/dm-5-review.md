# D5 — Push/pull a face: review report

Branch `claude/strange-sutherland-4f24f4`, from `main` after D4. Brief: `docs/direct-modeling.md`, D5.
Written without compiling (user's rule), then reviewed, compiled and tested by the main session.

## Checked in the review

It compiled as delivered. Two tests failed for a fault of the tests: their ray went exactly along the line between two triangles and
missed both. With the point moved, every side of the 14 shapes in 9 parents, and of the same shapes as holes, ends exactly where it was
dragged. Tried with the real mouse in the window on a box: dragging both ways, the preview, a typed
distance, the side at the origin, undo and redo. Not tried yet: `porta_carte` (sizes in variables) and "Add a new piece instead".

## What was done

- **`tools/push_pull.rs`**: the **Push/Pull** tool (key **P**), on one face. An orange arrow along the normal or a typed distance;
  1 mm steps, 0.1 mm with Ctrl. One change is one undo step.
  1. *The face has a size*: cube sides, top and bottom of cylinders and linear extrusions, side of a cylinder (radius or
     diameter, also when both `r1` and `r2` are written). The number changes where it comes from (D3). For the side at the
     origin, or with `center = true`, the object also moves so that the opposite side stays still. Holes and scaled parents are accounted for.
  2. *Any other flat face*: a `linear_extrude` of its outline, with `union()` or `difference()` around the whole object. It is added to the
     `union`/`difference` that is already there, if any.
  3. *Otherwise* the reason is shown on the button and in the panel.
- **`tools/outline.rs`**: outline of a flat face → code. Rectangles become `square`, circles `circle`, the rest `polygon`; holes are kept. D6 can reuse
  `border` and `piece`.
- The panel says what will change (`width = 20 → 25`, other uses, copies) and offers "Add a new piece instead".
- The face stays selected, also when it ends up on a new piece.

### Changes in shared files

| File | Change |
|---|---|
| `tools/mod.rs` | Registration; `Target::code` (path, text, provenance); `Follow::Beside`, and `Follow` is no longer `Eq`; the sharp edges of a `Preview::Mesh` are drawn over the model (D7's previews get them too) |
| `app.rs` | `Followed::moved` and its use in `apply_result` |
| `tools/tests.rs` | `code: None` in the `Target` literals; `PARENTS` and `STRETCHING` are `pub(super)` |
| `scad-syntax` | `edit::last_object_in`, with a test |

`elements.rs` was not touched. If D7's tests build a `Target`, they need `code: None`.

## Most likely to fail

1. **Compilation**: borrows in `push_pull.rs` (`Rc<Result<Face, String>>` read through `as_deref`), and the closures of the tests.
2. **`every_side_of_every_shape`** and `every_side_of_a_hole`: 14 shapes in 9 parents, every side, two distances. A failure in one
   combination may be the ray of the test leaving through another side; if a whole shape or parent fails, look at `Resize::new`.
3. **Expected texts of new pieces**: where a piece overlaps the object by 0.01 mm their sides are coplanar, and the kernel decides
   which of the two owns that strip. The next outline can then have `29.99` instead of `30`.
4. **`circle` in the outline** depends on the points of the hole being within 0.00001 mm of a regular polygon.
5. The arrow with the mouse, the panel and the preview in the window: only the logic is tested, not the drawing.

## Decisions

- **Rule 1 edits the innermost code** (the shape), so all its copies change, and the existing question is asked. **Rule 2 adds to the
  top-level statement**, so only the clicked face changes, whatever makes the object: no question.
- Each flat side of a cylinder with few sides (a hexagon, small holes with the default `$fn`) also changes the radius.
- The overlap is 0.01 mm, so heights read `linear_extrude(5.01)`.
- Sloping faces use `translate` and `rotate`, never `multmatrix`: angles are easier to read, and more precise with six decimals.
- If the Customizer gives a variable another value than the file, its size is not changed (it would have no effect): the panel says so, and
  a new piece is used.
- "Add a new piece instead" is forgotten when another face is selected, and after each change.

## Known limits

- When a variable is also used elsewhere (in a `translate` around, or for another side), the opposite side can move too. The panel says
  in how many other places it is used, not which.
- `r1 = a, r2 = a + 1`: pulling the side is not available (it is a cone). `r1 = a, r2 = a * 1` would change twice.
- With the default `$fn`, a new radius can change the number of sides: flat sides then end up slightly off.
- Cones, spheres, the round walls of an extrusion: not available. The 2D shape inside an extrusion is for D6.
- The outline of a new piece is made of numbers: it does not follow the object if its sizes change later.
- Below a face with overhanging walls, the overlap can stick out by up to about 0.01 mm.
- Cutting right through the object leaves no face to select.
- Shapes in included files get a new piece, if the call is in the open file.

## For the user to try

1. Open `porta_carte.scad`, press **P**, click the top of the box and drag the arrow. Read in the panel what will change, release, and
   check the variable in the code.
2. Ctrl+Z puts it back. During a drag, Esc cancels it.
3. On a `cube`, pull the side at the origin: the opposite one must not move, and the code gets a `translate`.
4. In a hole, pull the bottom (less deep) and the wall (narrower).
5. Tick **Add a new piece instead** and pull a face with a hole: the hole must go on through the new piece. Push another face in.
6. Pull a sloping face, then pull the same face again: now the height of the new piece changes.
7. In a model with a `for`, pull a face of one copy: the question must say how many will change.
