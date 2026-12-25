# Review: code editing library (D3)

Brief: `docs/direct-modeling.md`, D3. Only `scad-syntax` changed. **Nothing was compiled or run**: every
statement below comes from reading the code, and the first build is the reviewer's.

## What was done

`crates/scad-syntax/src/edit.rs` keeps the Customizer functions unchanged and gained submodules:

- `edit/text.rs`: `TextEdit`, `apply_edits`, `map_range`, `format_number`; indentation, comments and line endings.
- `edit/statement.rs`: `transform_statement`, `unwrap_statement`, `wrap_in_boolean`, `combine_statements`,
  `insert_statement_after`, `insert_at_end`, `duplicate_statement`, `repeat_statement`, `remove_statement`,
  `add_module`.
- `edit/argument.rs`: `find_argument`, `change_argument`.
- `edit/edit_tests.rs`: before/after cases and three round trips on `tests/compat`.

`EditError` has new variants (nothing outside the crate matches on it). `Refused` carries the reason to show.

## How to use it (D4, D5, D7)

- **Ranges** are exactly those of `SourceRef` / `Statement::span`: from the first modifier character to the final `;`
  or `}`, children included, without comments around. Anything else is `NotAStatement`.
- **Text**: the editor's buffer, which has no byte order mark and only `\n`. Files with both also work.
- Each function returns `Vec<TextEdit>` for the text it was given. Join the lists of several calls, then call
  `apply_edits` once: it refuses overlaps and results that do not parse. Lists for the *same* argument
  (X and Y of one `cube(10)`) can overlap: apply the first, then compute the second on the new text.
- `map_range` finds a statement again after the edits. A new call in front of it is not part of the result,
  except for a statement with `!`, where the call goes after the `!`.
- `change_argument` takes a **difference**, not the new value: only the evaluator knows the current value of a
  formula. For a radius written as a diameter the difference is still that of the radius.

## Decisions taken

| Case | Choice |
|---|---|
| `#`, `%`, `*` | Stay next to the statement: `translate(…) #cube(1);` |
| `!` | Goes outside the new call, which would otherwise have no effect |
| `translate` back to zero | The call is removed, unless a comment would be lost |
| `scale`, `rotate` on one axis, `color` | Updated in place like `translate` |
| `translate([w, 0, 0])` | Updated if only literal numbers change, otherwise nested |
| `cube(10)`, `cylinder(r = 5)`, one size changed | `cube([15, 10, 10])`, `cylinder(r1 = 7, r2 = 5)`; `shared` says it in advance |
| `cube(size)` with `size = [1, 2, 3]` | The number in the definition changes |
| `cube(size)` with `size` a module parameter | Refused: number or list cannot be told from the code |
| Module parameters, loop variables, variables of other files | Treated as expressions: `h + 1` |
| Copy of the first child of `difference()`, or in `intersection()` or a user's module | Object and copy in a `union()` |
| Removing the first child of a `difference()` with others | Refused: the next one would become the base |
| Removing the only child | Also removes the `translate(…)`, `for`, `if` around it; other modules keep `;` |
| Comments above a statement | Move with it when combined, stay when it is removed |
| Helper module already in the file | Kept if it has the same parameters, even if edited by hand; otherwise refused |

## Known limits

- Combining or removing objects among the children of a user's module changes `$children` and `children(i)`.
- Which variable an `include`d file defines or overrides is not known: only the open file is read.
- `uses` counts places in the text, not copies made by loops or repeated calls (that is D2's job).
- `$fn` and the other `$` variables are treated as expressions.
- Numbers are rounded to six decimals, those already in the code included when they are changed.
- The Customizer rule (before the first `{`, not in `[Hidden]`) is repeated here, because `scad-customizer`
  depends on this crate.
- `insta` is not a dependency of the crate: all expected texts are inline.

## To check first when compiling

1. Closures that return references or take `&&str` (`Args::find`, `given` in `locate`), and type inference of
   `.into()` from `TextSize` to `usize`.
2. The corpus tests: they take about 40 statements per file; if they are slow, lower that number in
   `some_instantiations`.
3. Round trips on files with unusual indentation (`Document::reindent`).

Nothing for the user to try: there is no visible change until D4.
