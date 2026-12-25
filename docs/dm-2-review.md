# D2 — Which object was hit: review report

Branch `claude/dm-2-instances-41b48f`, from `main` at `551fc1f`. Milestone D2 of `docs/direct-modeling.md`.
**Nothing was compiled or run** (user's rule); only `cargo fmt --all`.

## What was done

- **`geometry::instance`** (new module; `lib.rs` only declares it):
  - `Instance { source, placement: DMat4, shape, subtracted, resized }`;
  - `InstanceShape`: `Cube`, `Cylinder`, `Sphere`, `LinearExtrude`, `RotateExtrude`, `Other`;
  - `Side`: `PosX`, `NegX`, `PosY`, `NegY`, `Top`, `Bottom`, `Lateral`, `Start`, `End`;
  - `Instance::locate(point, normal) -> Option<SideHit { side, point, normal }>`: input in the model's coordinates,
    result in the shape's own. `InstanceShape::side_at` is the same test already in the shape's coordinates.
- **`mesher::RenderOutput`** gained `instances` and `triangle_instances` (parallel to `triangle_sources`,
  `u32::MAX` when unknown). Every evaluation of a 3D primitive or extrusion adds an instance, so the iterations of a loop are
  separate.
- **How it is traced**: `Geom::Poly` and the kernel's original IDs now carry the instance instead of the source, and
  `triangle_sources` is derived from the instance. `source_id` is called at the same points and in the same order, and
  each solid gets its kernel ID at the same moment as before, so meshes, triangle order and the existing lists should be
  identical. The batched booleans are untouched.
- **Placement** is taken when the primitive is evaluated. Inside `resize()` it restarts from the identity, and the
  scaling is inserted once it is known.
- **`subtracted`** flips for every child of a `difference()` after the first (`%` children do not count), so a
  hole in a hole is not subtracted.

## Decisions

- **`resize()`** keeps the shape: with the scaling in the placement it still describes the triangles exactly. The
  `resized` flag tells D5 that changing the shape's numbers does not simply change the size.
- **`hull()` and `minkowski()`** give one `Other` instance placed where the operation is. `minkowski()` with a single
  child returns the child unchanged, so the child's instance stays. `projection()` gives a 2D result (untraced).
  `render()` changes nothing in our engine, so the original shapes stay.
- **`instances` also lists objects without visible triangles** (covered by others, consumed by `hull()`, marked
  `%`). To count the copies of some code, D4 can count the instances with a given `source`. Those that
  are visible are the ones found in `triangle_instances`.
- **`locate`** returns `None` rather than guessing: shape `Other`, flattened placement, a point off the flat side, a normal no
  side has. It expects the outward normal of the model, as `Mesh::face_normal` gives it, and turns it around for
  subtracted instances.
- Walls of holes in an extruded profile are `Lateral`, like the outer walls: which 2D shape made them is D6's work.

## To check while compiling

1. New tests: unit tests in `crates/geometry/src/instance.rs`, and `crates/mesher/tests/instances.rs`. The latter expects
   exact triangle counts per side after a union of separate solids (`nested_placements`, loops): if Manifold splits
   a face differently, the count is wrong, not the feature.
2. `crates/mesher/src/eval.rs`: `resize` became the free function `resize_scale(&Geom, …) -> DVec3`, and the caller applies it.
3. The usual suites must be unchanged: text 239/239, params 17/17, geometry 45 exact, 73 equivalent, 0 failed.
4. Build time of `porta_carte` and of a BOSL2 example: not measured. The added work is one small record per primitive and one
   number per triangle.

## Known limits

- Nodes without a source location get no instance, as they get no source today. The evaluator gives
  one to every statement.
- A `%` or `#` object inside a `resize()` is drawn without the scaling. This was already so, and a `%`
  instance's placement matches what is drawn. Not fixed here.
- Nothing for the user to try: no visible change.
