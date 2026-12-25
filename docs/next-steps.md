# Next steps — brief for whoever continues the work

Self-contained document: the reader needs no context beyond the repository.
Updated on 2026-11-01, after milestone 3 (commit `8cde69a` on `main`).

---

## 0. Before you start

### Required reading
1. `CLAUDE.md`: project goal, decisions, stack, architecture, status, commands, environment.
2. `docs/openscad-behavior.md`: observed behavior of OpenSCAD (messages, numbers, CSG,
   export). It is the project's "specification".
3. `tests/compat/README.md` and `tests/compat/geometry/README.md`: how the test benches work.
4. The code of the crate you are working on (each crate has a description at the top of `lib.rs`).

### Project rules (non-negotiable)
- **Clean-room.** Never read or copy the OpenSCAD C++ source (GPL). Behavior is derived only by
  running OpenSCAD Nightly (`C:\Program Files\OpenSCAD (Nightly)\openscad.exe`,
  with `--backend=manifold`) and from the public manual. The derived rules must be documented in
  comments and, if general, in `docs/openscad-behavior.md`.
- **No `unsafe`** outside `crates/manifold` (the workspace has `unsafe_code = "deny"`).
- **Never edit by hand** the expected files in `tests/compat/expected` and `tests/compat/geometry/expected`.
  They are regenerated only from OpenSCAD with `--update-expected`, and only for new cases.
- **The engine does not depend on the UI**: `scad-*`, `geometry`, `mesher`, `mesh-io` must not
  depend on `app`, `render` or `egui`.
- **Language**: all repository content (code, comments, identifiers, documentation, UI strings,
  commit messages) is in English; only the conversation with the user is in Italian. Messages that
  imitate OpenSCAD keep its exact English.
- **Never lose user data.** Write user files (`.scad`, `<stem>.json`, exports) atomically
  (temporary file + rename, `scad_customizer::write_file_atomic`), never overwrite a file that could
  not be parsed, never rewrite a value that changed on disk since it was read, and ask before
  replacing or deleting something the user named.
- **Style**: imitate the surrounding code (comment density, names, idioms). `cargo fmt --all`.

### Mandatory checks before every commit
```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets          # must report 0 warnings
cargo test --workspace
cargo build -p scadr
cargo run -p compat-runner                      # text suite: must stay at 239/239
cargo run -p compat-runner -- --geometry        # geometry suite: 117 cases, none failed
```
The geometry suite must not get worse: no case fails today. An EXACT case that becomes EQUIVALENT is a regression that must be explained.

### Practical notes on the environment (Windows 11, PowerShell 5.1)
- Shells opened before the tools were installed do not see the PATH: start commands
  with `$env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User');`
- **Python is not installed**: use the editing tools to modify files, not Python scripts.
- **Multi-line commit messages**: PowerShell 5.1 mangles `-m` with quotes; write the
  message to a file and use `git commit -F file`. End every message with
  `Co-Authored-By: <model> <address>` as in the existing commits.
- PowerShell 5.1 `Set-Content`/`Out-File` add a UTF-8 BOM: for files read by other
  programs (RON, JSON) use `[IO.File]::WriteAllText`.
- Temporary files go in `out\` (ignored by git).
- The GPU is an RTX 5080 (plus an integrated AMD one); the app uses Vulkan on the NVIDIA.

### Delivery workflow (it has worked well so far)
- Work on a dedicated **branch** (e.g. `m5-model-to-code`), with small, atomic commits and
  conventional messages (`feat(crate): …`, `fix(crate): …`).
- At the end, write `docs/<branch>-review.md` with: summary, verification results,
  commit-by-commit detail (what and why), points of attention for the review.
- Do not push and do not merge into `main`: Claude does the review and the merge.
- Update the "Status" section of `CLAUDE.md` with a dated entry.

---

## 1. Current status in brief

| Area | Status |
|---|---|
| Language (parser + interpreter) | Complete, 239/239 cases identical to OpenSCAD; BOSL2's 985 regression tests 976 identical |
| Geometry (`crates/mesher`) | 117/117 cases equivalent to OpenSCAD, 51 triangle for triangle |
| `scadr` CLI | `-o x.csg/.echo/.stl/.off/.param`, `-p`/`-P` presets, `-D`, `-L`, `--enable`, `--export-format`; OpenSCAD messages and exit codes |
| App | Opens `.scad`/`.stl`, background computation, console, automatic reload, transparent `#`/`%`, STL export, persistent settings (constant frame rate for OLED/G-Sync), Customizer panel with presets and "Apply to file" |
| Customizer | 17/17 `.param` cases identical to OpenSCAD; `scad-customizer` crate |
| Model → code | Click on the model: chain of calls, code excerpt, blue highlight of the selected code's geometry (§3.1, done) |
| Missing | OBJ import and export, PNG `surface()`, remaining BOSL2 geometry differences, AI |

To be confirmed by the user (cannot be verified automatically on this machine, simulated clicks
do not reach the window): mouse interaction in the viewport, export from the menu, absence of
flicker on their OLED monitor with the constant frame rate.

---

## 2. Milestone 4 — Customizer (done, merged into `main` on 2026-11-01)

Kept as a record of the specification; see `docs/m4-customizer-review.md` for what was built.
The next work is the backlog in §3, starting from §3.1.

Goal for the user: open a `.scad`, see a panel with the project's parameters
(sliders, checkboxes, drop-down menus), move them and see the model update immediately; save and
recall combinations of values (presets) compatible with OpenSCAD.

The real test files are `examples/porta_carte.scad` and `examples/separatore.scad`: they use tabs
(`/* [Pezzo] */`, `/* [Hidden] */`), drop-down menus (`// [stampa, scatola, …]`), ranges
(`// [30:1:270]`, `// [-0.25:0.05:0.6]`), booleans and strings, and descriptive comments on the
previous line. They must work perfectly.

### 2.1 Parameter extraction (engine, no UI)
- New module (in `scad-syntax` or a new crate `scad-customizer`) that, from the **lossless CST**,
  extracts the parameters of the main file: name, default value, type, constraints, description,
  tab (group), line/span of the assignment.
- Rules to be derived **from the oracle**: OpenSCAD exports parameters with
  `openscad -o out.param file.scad` (`param` format, JSON). Use it to establish precisely:
  - which assignments are parameters (top-level only, literal value only, up to where in the
    file, effect of `/* [Hidden] */` and of tabs);
  - syntax of the constraints in the trailing comment: `// [min:max]`, `// [min:step:max]`, `// [a, b, c]`,
    `// [10:Piccolo, 20:Grande]` (value:label), maximum string length, step only;
  - description from the comment on the previous line;
  - types: number, boolean, string, vector of numbers (up to 4 elements).
- **Compatibility tests**: add a corpus (e.g. `tests/compat/params/`) with `.scad` cases
  and the expected `.param` generated by OpenSCAD, and a `--params` mode in `tools/compat-runner`
  that compares the JSON we produce (add the `-o x.param` export to `scadr`).
  Include the user's two files.

### 2.2 Applying the values
- Use `EvalOptions::defines` (`crates/scad-eval/src/eval.rs`): it already has the semantics of
  OpenSCAD's `-D` (it replaces the expression at the original position, without a reassignment
  warning; invalid `-D`s produce a warning). A function is needed that formats a Customizer value
  as an OpenSCAD literal (escaped strings, numbers with enough digits not to lose
  precision, vectors, booleans).

### 2.3 OpenSCAD-compatible presets
- OpenSCAD JSON format (`<file_name>.json` next to the `.scad`):
  `{"parameterSets": {"name": {"param": "value"}}, "fileFormatVersion": "1"}` (verify with
  the oracle: `openscad -p preset.json -P name -o x.csg file.scad`).
- Read, select, save, rename and delete sets, preserving existing sets and keys.
- `scadr` must support `-p file.json -P name` like OpenSCAD, with comparison tests.

### 2.4 User interface (`app` crate)
- "Parameters" panel (on the right, or in place of the Model panel when the file has parameters):
  collapsible groups per tab, one control per type:
  - number with a range → slider + numeric field (respecting step and decimals);
  - number without a range → numeric field with dragging;
  - list of values → drop-down menu (with labels if present);
  - boolean → checkbox; string → text field (with maximum length); vector → 2–4 fields.
- Description as a tooltip or as text below the control; button to reset to the default (per
  parameter and global); indication of modified parameters.
- Live update: recompute with *debounce* (~100–150 ms) while the slider moves; the
  worker (`crates/app/src/worker.rs`) already cancels the previous computation. Keep the
  camera still (already the case) and show the computation time.
- Presets: drop-down menu of the sets + Save / Save as / Delete.
- When the file on disk changes (automatic reload), keep the modified values if the
  parameter still exists with the same type.
- Persistence: remember the last used values per file (in eframe storage, like the
  settings in `crates/app/src/settings.rs`).

### 2.5 Writing values back to the file (optional but important for the future)
- "Apply to file" command: rewrites only the assignment's literal in the source using the
  rowan CST (comments and formatting intact). It is the same operation that the AI assistant
  and direct modeling will need: implement it as a reusable function in `scad-syntax`
  (e.g. `replace_assignment_value(text, name, new_literal) -> Result<String, _>`) with tests.

### 2.6 Performance
- Evaluation ~1 ms and geometry 40–80 ms on the user's models (debug build): enough for the
  live slider. Measure in release too. If a real model exceeds ~200 ms, consider a
  cache of results per CSG subtree (node hash → mesh) in the mesher; document the
  choice before implementing it. (Done on 2026-12-26 for 3D `hull()` and `minkowski()`:
  `crates/mesher/src/cache.rs`; booleans are still computed every time.)

### 2.7 M4 acceptance criteria
- Parameter corpus: all cases identical to OpenSCAD; presets: `-p/-P` identical to OpenSCAD.
- In the user's files all parameters appear with the right tabs; changing `PEZZO`,
  `N_FILE`, `LUNGHEZZA`, `SERRAGGIO`, `TESTO`, `FINESTRA` updates the model and it matches
  the OpenSCAD export with the same `-D`s (verifiable with `compat-runner --geometry` and the
  `// compat-args:` directive).
- No regressions in the checks of §0.

---

## 3. Next work (in order of value for the user)

### 3.1 Click on the model → code (done on 2026-11-01)
- Built with a CPU raycast (`geometry::Mesh::raycast`, `render::Scene::pick_ray`) and the chain
  of calls behind every triangle (`mesher::RenderOutput::source_paths`); UI in
  `crates/app/src/selection.rs`. The selection is blue, not yellow: the model is already yellow.
- Possible follow-ups: picking 2D results (planar outlines are not traced), a BVH if very large
  models make the brute-force raycast slow (it is linear in the triangle count, run only on
  click), hover preview, and "cursor on the line" once the editor exists (§3.2).

### 3.2 Integrated editor (done on 2026-11-06)
- `crates/app/src/editor.rs`: egui `TextEdit` colored by the `scad-syntax` lexer, line numbers,
  underlined parse errors (listed above the code, click to jump), Ctrl+S / Save, unsaved-changes
  question before opening another file or quitting, "changed on disk" bar when the file changes
  under unsaved edits. The worker evaluates the buffer (`Worker::submit(path, source, …)`), live
  after a 300 ms typing pause (setting "Update the model while typing"). The Customizer reads
  parameters from the buffer; "Apply to file" rewrites the buffer and saves it when it had no
  other unsaved edits. Click on the model → the code is shown in blue in the editor and the
  cursor moves there. The file's BOM and CRLF line endings are kept; non-UTF-8 files open
  read-only.
- Cursor in the editor → model (done on 2026-11-06): moving the cursor (click, arrow keys)
  selects the innermost code under it that made geometry (`Provenance::select_at`), highlighted
  in blue on the model and in the editor; inside the current selection nothing changes, on code
  that made nothing (comments, module headers) the selection is cleared; ignored while the
  edited text is not evaluated yet.
- Evaluation messages underlined (done on 2026-11-28): warnings and errors of the interpreter
  (`scad_eval::Message::span`) and of the mesher about the open file are underlined (orange /
  red), listed above the code and color the line numbers; they disappear while the text changes
  and come back with the next evaluation.
- Possible follow-ups: find/replace, editing included files, auto-indent and bracket matching,
  marks for messages raised inside included files (today only the open file).

### 3.3 3MF export (done on 2026-11-28, branch `m5-3mf-export`)
- `mesh_io::write_3mf` / `read_3mf` (`crates/mesh-io/src/threemf.rs`) on a small ZIP module
  (`zip.rs`, deflate with `miniz_oxide`); `scadr -o x.3mf`; File → Export 3MF… (Ctrl+Shift+E) and
  opening `.3mf` files in the app; `import("x.3mf")` identical to OpenSCAD. Per-triangle colors
  come from the outermost `color()` (`mesher::RenderOutput::triangle_colors`). Rules and the
  deliberate differences from OpenSCAD: `docs/openscad-behavior.md` §16.6b.
- Possible follow-ups: OBJ export; one 3MF object per top-level part (slicers could then move
  them separately); `color()` colors in the web viewer API;
  colors of imported 3MF files.

### 3.4 Known geometry gaps
- Sphere `style="octa"` with `$fn > 12`: inner points off by ~0.05.
- `import(center/scale)` ignored for 3D files.
- DXF drawings where more than two segments meet at a point: OpenSCAD's rule not found
  (`docs/openscad-behavior.md` §16.6d).
- OBJ import; `surface()` from PNG; `dxf_dim()` / `dxf_cross()`.
- Done on 2026-12-24 (branch `m5-svg-dxf-import`): SVG and DXF import, `linear_extrude` edge subdivision
  (non-uniform scale and `segments`).
- Every fix must come with cases in `tests/compat/geometry` (generated by OpenSCAD).

### 3.5 Milestone 6 — compatibility with real libraries (started 2026-11-06)
- Libraries cloned outside the repository in `D:\Software\Personal\OpenSCAD-libraries`
  (`BOSL2`, `MCAD`); OpenSCAD Nightly also bundles MCAD in its `libraries` folder.
- **BOSL2**: `cargo run -p compat-runner -- --scadtest ..\OpenSCAD-libraries\BOSL2
  --update-expected` turns its `tests/*.scadtest` (985 tests) into cases under
  `target/scadtest/BOSL2` and records OpenSCAD's output (about 80 s); the same command without
  `--update-expected` compares (about 40 s with a release `scadr`). From 64.4% to **99.1%**
  (976/985) after these fixes, each covered by a small case in `tests/compat/cases`:
  range direction warnings only for literal ranges, "Unable to convert" range warnings,
  `is_undef(x)` without "unknown variable" warning, `$children` read lexically (BOSL2's
  `attachable()`), C-style `for` updates in order, `$` variables kept across tail calls
  (`arc($fn=…)`), builtin functions taking arguments in source order ignoring names
  (`search(…, num_returns_per_match=1)`), `search()` with vector keys, argument-count warnings,
  `assignment to "x"` and `called by 'if'` TRACE frames, range equality with NaN and range
  ordering, vector/matrix products summed from +0, message paths relative to the main file
  (`../lib/x.scad`), line breaks typed inside strings dropped, `polyhedron()` faces validated
  like OpenSCAD (`triangles=` no longer accepted), builtin parameter warnings before the
  children's, repeated polyhedron points merged by position.
- Remaining BOSL2 differences (9): last-bit floating point results. `rotate([x,y,z])` signs of
  zero (`transforms__test_yrot`); `atan2()` returns exact 90°/45°/60° in some near cases where
  we are one ulp off (no simple formula found: the conversion is not plain `r*180/π`); BOSL2's
  `segs()` then rounds up one more segment in a few roundings (e.g. `cyl(rounding2=2, $fn=32)`
  has one more ring of 32 vertices: valid geometry, 0.01% volume).
- **MCAD**: one case per file (`include` of each of its 36 files): 35/36 identical; the
  remaining one includes `MCAD/units.scad`, found by OpenSCAD in its own installation folder.
  Product decision pending: bundle MCAD (LGPL-2.1) with the app, or tell the user to install it.
- Performance: BOSL2 models 0.15–0.30 s versus 0.47–0.63 s for OpenSCAD (CSG and STL export).
- Geometry of BOSL2's documentation examples (2026-11-28, brief §3.5a, report
  `docs/m6-bosl2-geometry-review.md`): `compat-runner --scadexamples <LIBRARY>`; 2,597 examples
  compared, **94.3% exact or equivalent** (from 89.5%), 149 failing. BOSL2 regression tests on
  the current clone: 1021/1025.
- Next: triage the 149 remaining example failures into causes with minimal reproductions
  (`vnf`, `rounding`, `shapes3d`, `skin`, `beziers` first; OpenSCAD's quad split rule), then a
  corpus of real user models with libraries.

### 3.5a Brief (2026-11-28): geometry of BOSL2's documentation examples

Goal: the 3D (and 2D) geometry of BOSL2's ~2,800 documentation examples compared with OpenSCAD,
then the engine fixed until as many as possible are EXACT or EQUIVALENT. Today only BOSL2's text
regression tests are compared (976/985); its geometry never was.

Work on branch `m6-bosl2-geometry` (already created, in the worktree `C:\Software\wt-bosl2`),
small conventional commits. Do not push, do not merge: Claude reviews and merges.

Libraries on this PC (git clones, outside the repository): `C:\Software\OpenSCAD-libraries\BOSL2`
and `...\MCAD` (on the work PC they are under `D:\Software\Personal\OpenSCAD-libraries`: keep the
path an argument, never hard-code it). The oracle on this PC is OpenSCAD Nightly 2026.10.22
(`C:\Program Files\OpenSCAD (Nightly)\openscad.com`, `--backend=manifold`).

#### A. Extract the examples (`compat-runner --scadexamples <LIBRARY>`)
- New mode in `tools/compat-runner`, modeled on `--scadtest` (`scadtest.rs`): generated cases go
  to `<workspace>/target/scadexamples/<library>/cases`, expected results (recorded with
  `--update-expected`) to `.../expected`; nothing is committed under `tests/compat` for this
  corpus. Expected files are regenerated only from OpenSCAD, never edited.
- BOSL2's documentation format (read the files themselves; also its `.openscad_docsgen_rc` and
  docs tooling if present in the clone): `// Example(...): Title` followed by indented `//   code`
  lines; `// Examples(...):` means every code line is a separate example. Each file declares what
  its examples include (`// Includes:` block, e.g. `include <BOSL2/std.scad>` plus the file
  itself); reproduce that exactly. Tags inside `(...)`: `2D`, `3D`, `NORENDER`, `Anim`,
  `FlatSpin`, `Spin`, `VPR`/`VPD`/`VPT` (camera only), `Big`/`Med`/`Small` (image size only)...
- Case names must be stable and readable: `<file>__<index>_<slug>` (e.g.
  `shapes3d__012_rounded_edges_and_corners`).
- Skip, and count as skipped with the reason: `NORENDER`, animations (`Anim`, examples using
  `$t`), examples that render nothing in OpenSCAD.
- 3D examples: compare like `--geometry` (ASCII STL metrics, EXACT / EQUIVALENT / FAIL, reuse
  `geometry.rs` and `metrics.rs`). 2D examples: `scadr` cannot export 2D yet, so wrap the example
  in `linear_extrude(height = 1)` on **both** sides and compare the result as 3D; report 2D and 3D
  results separately.
- Messages (stderr): compare normalized like the other modes, but report message-only
  differences separately from geometry failures.
- Performance: run in parallel (`-j`), per-case timeout (default 60 s), a `--filter`, and a
  summary that groups failures by first differing metric and by BOSL2 file. Use a release
  `scadr` (`--engine`), note the total time of both engines.

#### B. Fix the engine
- Triage the failures by cause (count how many examples each cause explains) and fix them in
  order of how many examples they unlock, in `crates/mesher`, `crates/scad-eval` or wherever the
  cause is. For each fix add a **small** case to `tests/compat/geometry/cases` (or the text suite
  for non-geometry fixes) with its expected file generated by OpenSCAD (`--update-expected
  --filter <case>`), so the fix is protected without BOSL2.
- Rules from §0 apply in full: clean-room (derive behavior only by running OpenSCAD and from the
  manual; document the rule in comments and, when general, in `docs/openscad-behavior.md`), no
  `unsafe` outside `crates/manifold`, the engine must not depend on the UI.
- Known differences you may meet: §3.4 (`linear_extrude` with non-uniform scale, `octa` sphere,
  `segments=`), and BOSL2's last-bit floating point differences in §3.5 (one extra segment from
  `segs()`): when a FAIL comes from such a last-bit difference, report it, do not chase it
  forever.
- Do not regress: text suite 236/236, `--params` 17/17, `--geometry` today 42 exact / 60
  equivalent / 1 failed, BOSL2 `--scadtest` 976/985 (run it against the same BOSL2 clone), MCAD
  35/36. An EXACT case that becomes EQUIVALENT must be explained.

#### C. Report
- `docs/m6-bosl2-geometry-review.md`: how to run the corpus, the numbers before and after each fix
  (3D and 2D, exact / equivalent / failed / skipped, timings of both engines), the fixes commit by
  commit, the remaining failures grouped by cause with one minimal reproduction each, and
  anything you could not verify.
- Update §3.5 here and the "Status" section of `CLAUDE.md` with the results.

### 3.5b WebAssembly
- The 3D viewer runs in the browser (`crates/web-viewer`); the next steps for `.scad` files in
  the browser (Manifold port first) are in `docs/web.md`.

### 3.6 Distribution: GitHub releases, installer, in-app update (brief of 2026-11-28)

Goal for the user: never compile Rust again. Download an installer from GitHub, install without
administrator rights, and update from inside the app with one click.

Product decisions already taken by the user (do not change them):
- Product name for now: **OpenSCAD-Rust** (exe, installer, Start menu). The final name will come
  later, so keep it in **one place** per file type (a constant in Rust, a `#define` in the
  installer script, an `env` in the workflow).
- Installer: **per user, no administrator rights** (Inno Setup, `PrivilegesRequired=lowest`,
  installed in `{localappdata}\Programs\OpenSCAD-Rust`), so updates are silent, without UAC.
- Updates: **check at startup + button**. At startup the app asks GitHub whether a newer release
  exists (at most once a day, can be turned off in Settings) and shows a notice; a button
  downloads, installs and restarts. "Help → Check for updates…" checks on demand.

Work on branch `release-installer` (already created), small commits, conventional messages. Do
not push, do not create tags or releases, do not merge: Claude reviews and merges.

#### A. Release workflow (`.github/workflows/release.yml`)
- Triggers: `push` of tags `v*` (publishes a GitHub Release) and `workflow_dispatch` (builds
  everything and uploads the files as workflow artifacts only, no release: a dry run).
- `windows-latest`, same toolchain setup and caches as `ci.yml`. Check that the tag (`v0.2.0`)
  equals `version` in the root `Cargo.toml` (`[workspace.package]`) and fail otherwise.
- `cargo build --release -p app -p scadr`. Builds must not depend on the local
  `CMAKE_GENERATOR` workaround (see CLAUDE.md "Development environment"); CI already builds
  Manifold, imitate `ci.yml`.
- Assets of the release, with the version in the names:
  - `OpenSCAD-Rust-<version>-setup.exe` (the installer);
  - `OpenSCAD-Rust-<version>-portable.zip` (`OpenSCAD-Rust.exe`, `scadr.exe`, `LICENSE`,
    `README.md`);
  - `SHA256SUMS.txt` (`<sha256>  <file name>` lines, lowercase hex, for both files).
- Inno Setup: use it if the runner has it, otherwise install it (e.g. `choco install innosetup
  -y`); pass the version with `/DAppVersion=...`.
- Release notes: GitHub's generated notes are enough (`gh release create --generate-notes`, or
  the `softprops/action-gh-release` action with `generate_release_notes: true`). Mark versions
  with a `-` suffix (`v0.2.0-beta.1`) as pre-releases.
- Permissions: `contents: write` only for the release job.

#### B. Icon and executable metadata
- An application icon (`crates/app/assets/icon.ico`, 16/32/48/256 px, plus the PNG it comes
  from). No logo exists yet: draw a simple, clean placeholder of your own (e.g. a yellow
  OpenSCAD-like cube with a "</>" or similar mark on a dark rounded square), generated by a
  small script committed next to it so it can be redone; never copy OpenSCAD's logo.
- Embed it in `app.exe` with a Windows-only build script (`embed-resource` or `winresource`
  crate, `[target.'cfg(windows)'.build-dependencies]`), with version info (product name,
  version from `CARGO_PKG_VERSION`, description). Also set it as the window icon in eframe
  (`ViewportBuilder::with_icon`). The build must keep working on Linux and for wasm32 (CI).
- The installed exe is named `OpenSCAD-Rust.exe` (rename in the installer/zip, keep the crate
  name `app` so `cargo run -p app` still works).

#### C. Installer (`installer/OpenSCAD-Rust.iss`)
- Fixed `AppId` GUID (generate one once, never change it: updates depend on it),
  `PrivilegesRequired=lowest`, `DefaultDirName={localappdata}\Programs\OpenSCAD-Rust`,
  `DisableProgramGroupPage=yes`, Start menu shortcut, optional desktop shortcut (unchecked task),
  optional `.scad` file association for the current user (unchecked task, `HKCU` only),
  uninstaller, `LICENSE` shown, `scadr.exe` installed next to the app, the icon,
  `CloseApplications=yes` (the app may be running during an update).
- Silent update support: the app runs the installer with `/VERYSILENT /SUPPRESSMSGBOXES
  /NORESTART /CLOSEAPPLICATIONS` plus a custom switch (e.g. `/RELAUNCH`) after which the
  installer starts the app again (`[Run]` entry with a `Check:` on that switch, `nowait`).
- Document how to build it locally in `docs/release.md`. You may install Inno Setup on this PC
  for testing **for the current user only** (`winget install JRSoftware.InnoSetup --scope user`,
  or the official installer with `/CURRENTUSER`); test install, update over an older install,
  silent mode with relaunch, and uninstall. Use `out\` for temporary files.

#### D. In-app update (`crates/app/src/update.rs`)
- Source of truth: `https://api.github.com/repos/paulkada-coding/OpenSCAD-Rust/releases/latest`
  (repository owner/name in one constant). Ignore drafts; pre-releases are never offered (the
  `latest` endpoint already skips them). Compare the tag (strip `v`) with
  `env!("CARGO_PKG_VERSION")` using semantic versioning (the `semver` crate is fine).
- HTTP: a small blocking client in a background thread (`ureq` with rustls is preferred over
  `reqwest` + `tokio`: fewer dependencies); `serde_json` for the response. Send only a generic
  `User-Agent: OpenSCAD-Rust/<version>` and `Accept: application/vnd.github+json`; no personal
  data, no tokens, no telemetry. Timeouts (e.g. 10 s connect, 60 s read); handle the GitHub rate
  limit (HTTP 403/429) as "try later".
- Install flow (button "Update to vX.Y.Z" in a notice and in the Help menu):
  1. download the `-setup.exe` asset and `SHA256SUMS.txt` to a fresh folder under the user's temp
     directory, with progress shown in the status bar and a Cancel option;
  2. verify the SHA-256 (`sha2` crate) against `SHA256SUMS.txt`; on mismatch or missing entry,
     delete the download and report an error: never run an unverified file;
  3. if the editor has unsaved changes, reuse the existing unsaved-changes question
     (`AfterUnsaved` in `app.rs`) before quitting: Save / Don't save / Cancel;
  4. start the installer with the silent switches and `/RELAUNCH`, then close the app.
- Only installed copies can update themselves: detect it (e.g. the exe lives in the Inno install
  folder, next to `unins000.exe`). A portable or `cargo run` copy shows "A new version is
  available" with a button that opens the release page in the browser instead.
- Startup check: in the background, at most once every 24 h (store the last check time and the
  last version announced in the eframe storage, like `settings.rs`); failures at startup are
  silent (logged), failures of a manual check are shown. New setting in Settings: "Check for
  updates at startup" (default on). Add `#[serde(default)]` where needed so existing
  `app.ron` files still load.
- UI: a Help menu with "Check for updates…" and "About OpenSCAD-Rust" (version, license
  GPL-3.0-or-later, link to the repository). The notice must not steal focus or block work.
- Unit tests without network: version comparison (including pre-release tags), picking the
  setup asset from a sample GitHub JSON response, parsing `SHA256SUMS.txt`, checksum mismatch.
- Keep the module self-contained and native only; the engine crates must not gain network
  dependencies.

#### E. Documentation
- `docs/release.md`: how to cut a release (bump `version` in the root `Cargo.toml`, commit,
  `git tag v0.2.0`, push the tag; what the workflow does; how to test with `workflow_dispatch`).
  Mention that the exe and installer are **not code-signed**, so Windows SmartScreen shows
  "Windows protected your PC" the first time (More info → Run anyway); signing is a later option.
- README: a "Download" section at the top (Releases page, installer vs portable zip, the
  SmartScreen note) before the build instructions.
- CLAUDE.md: a dated "Decisions" row (per-user Inno Setup installer, GitHub Releases, in-app
  update with checksum verification) and a "Status" entry; update the architecture tree
  (`installer/`, `update.rs`).
- Review guide `docs/release-installer-review.md` (summary, verification results, commit by
  commit, points of attention), as in previous milestones.

#### Acceptance criteria
- The checks of §0 pass (fmt, clippy with 0 warnings, tests, compat suites unchanged:
  236/236, 17/17 params, geometry 42 exact / 60 equivalent / 1 failed), and the wasm32 clippy
  job of `ci.yml` still passes.
- `release.yml` is valid YAML and every step was checked as far as possible locally (the same
  commands run in PowerShell); the installer was built and tested locally (install, silent
  update with relaunch, uninstall).
- The update logic was exercised against the real GitHub API (today the repository has no
  release, so "no release found" must be handled gracefully) and, for the install path, against a
  local fake release (e.g. a temporary local HTTP server or a test hook that points the base URL
  elsewhere, compiled only in tests or behind an environment variable documented as
  developer-only).

### 3.7 Milestones 7–8 — AI and direct modeling
- Postponed. The foundations are ready: lossless CST for surgical code edits, headless
  PNG rendering (`render::render_image`) as the model's "eyes", triangle→source
  provenance. They require product decisions from the user before starting.
- Direct modeling: roadmap and briefs in `docs/direct-modeling.md` (2026-12-25), from the ideas discussed
  with the user on 2026-11-06.
  Rule: every button writes readable OpenSCAD code through the CST; the `.scad` file stays the
  project. Proposed order:
  1. wrap the selected code: move/rotate/scale/mirror (with handles in the viewport),
     union/difference/intersection of two selections, insert primitives, duplicate and
     linear/circular patterns (`for`);
  2. push/pull a face of a primitive (`cube`, `cylinder`…): rewrite its size (or the
     Customizer variable behind it) and the `translate` when needed; extrude a 2D shape
     (`linear_extrude`, `rotate_extrude`);
  3. fillets and chamfers where OpenSCAD can express them: masks subtracted along straight
     edges (as BOSL2 does), `offset(r)` on 2D profiles, rounded boxes/cylinders, `minkowski()`
     for a whole object. Fillets on arbitrary curved edges would need a B-rep kernel
     (OpenCascade): not planned.
