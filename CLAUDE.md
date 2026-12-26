# Project: native OpenSCAD engine and app in Rust (PromptSCAD)

Desktop app to open, parametrize, display (GPU) and export to STL/3MF OpenSCAD projects,
built on an **OpenSCAD interpreter written from scratch in Rust** (it does not use the OpenSCAD
binary at runtime). Prepared for direct 3D modelling and an integrated AI assistant
(Claude / Gemini).

Repository: https://github.com/paulkada-coding/PromptSCAD (branch `main`). Up to version 0.4.0 the app and the repository were called
OpenSCAD-Rust; the folders of the clones still are.

> This file is maintained by Claude: update it at every decision or milestone
> ("Decisions", "Status" and "Roadmap" sections).

## User and way of working

- The user speaks Italian: **talk to the user in Italian**.
- **Everything in the repository is in English**: code, identifiers, comments, documentation,
  UI strings, commit messages.
- The user does not know Rust: Claude owns all the source code. Explain choices in plain terms,
  ask for confirmation only on product decisions.
- Use parallel agents when there are independent parts (separate crates, research, tests).
- At every milestone the user tries the app and provides real `.scad` files as test cases.

## Decisions

| Date | Decision | Reason |
|---|---|---|
| 2026-10-31 | Option B: native OpenSCAD interpreter in Rust | Geometry→code source mapping, incremental rendering, lossless code editing (modelling and AI), a single executable |
| 2026-10-31 | Windows only for now; code portable to macOS/Linux | Keep Windows-specific APIs in isolated modules |
| 2026-10-31 | Visual Studio Build Tools **2022** (not 2026) | Best compatibility with the Rust/CMake ecosystem; 2026 brings no benefit for us |
| 2026-10-31 | Official OpenSCAD (Nightly) used **only as a test oracle** | Automatic comparison of results to measure compatibility |
| 2026-10-31 | **Constant** frame rate by default (Settings → Display), "on demand" optional | With G-Sync/VRR, irregular frames change the monitor's refresh rate and the user's OLED panels flicker |
| 2026-11-01 | License **GPL-3.0-or-later** (user's choice); README, GitHub Actions CI (Windows) | Publishing on GitHub; bundled parts (Manifold Apache-2.0, Clipper2 BSL-1.0, OFL fonts) are compatible |
| 2026-11-01 | All repository content in English, including the app UI | Public repository; an Italian UI translation can come later through i18n |
| 2026-11-01 | UI stays **egui/eframe + wgpu** (no Tauri); project prepared for **WebAssembly**: shared `viewer` crate + `web-viewer` (wasm, JS API) | egui/wgpu already run on Windows, macOS, Linux and the web (verified on Linux and in Chromium); Tauri would mean rewriting the UI in HTML/JS and a webview dependency for no new platform. The user wants the 3D render in a future web app |
| 2026-11-01 | Model → code picking with a **CPU raycast** (not a GPU ID buffer); selection drawn in **blue** | Raycast: simple, testable without a GPU, reusable by direct modelling and the AI, < 1 ms on the user's models. Blue: the model is already OpenSCAD yellow, back faces green, `#` red |
| 2026-11-28 | Per-user **Inno Setup** installer (`PrivilegesRequired=lowest`), **GitHub Releases**, and **in-app updates** (`ureq` + rustls, `SHA256SUMS.txt` verification) | Users can install and update silently without administrator rights or compiling Rust; checksum verification prevents running unverified downloads; portable copies link to the Releases page |
| 2026-12-24 | **Manifold 4.0** and **wgpu 31**, on the user's request, although OpenSCAD still uses Manifold 3.5.5 and egui wgpu 30 | Same solids as OpenSCAD, with other triangulations of flat faces. 2D stays on Clipper2, like OpenSCAD. `third_party/` goes away when egui supports wgpu 31 |
| 2026-12-25 | Dev builds carry only line tables for our crates and **no debug information for dependencies**; delete `target/debug` after large dependency updates | `target` had grown to 31 GB: Cargo never removes the files of older builds. Backtraces still show file and line |
| 2026-12-26 | wgpu, egui and Manifold confirmed; slow 3D results (`hull`, `minkowski`) are **kept and used again** (`mesher::MeshCache`) | Review asked by the user: the renderer is not what costs time, computing the same solids again is |
| 2026-12-26 | App laid out like a **CAD program**: ribbon of tools, model tree, properties, view cube; Lucide icons, colors of RustyServices, dark and light | Asked by the user: simple for people used to 3D design. Code stays one click away (Code tab) |
| 2026-12-26 | The app is called **PromptSCAD** | Chosen by the user. `AppId` of the installer unchanged; every release also has the installer under the old name, or versions up to 0.4.0 would stop updating |

## Stack

| Area | Technology |
|---|---|
| Lexer / parser | `logos` + hand-written recursive parser + `rowan` (lossless CST, error recovery) |
| Interpreter | tree-walking over a typed AST (bytecode later), `stacker` for deep recursion |
| 3D CSG kernel | Manifold (C++, Apache-2.0) via Rust bindings |
| 2D | Clipper2 on integer coordinates |
| Fonts (`text()`) | `skrifa` + `rustybuzz` + `fontdb`, bundled Liberation Sans (crate `scad-font`) |
| Rendering | `wgpu` (DX12/Vulkan/Metal) + WGSL shaders; `HighPerformance` adapter (PC with RTX 5080 + AMD iGPU) |
| UI | `egui` / `eframe` + `egui_dock` |
| Export | STL (binary/ASCII), 3MF, OBJ; SVG/DXF for 2D |
| AI | `reqwest` + `tokio`, `LlmProvider` trait (Claude, Gemini), tool use + viewport screenshots |
| Tests | `insta`, `cargo-fuzz`, `compat-runner` against OpenSCAD |

License constraint: do not copy OpenSCAD source code (GPL). Clean-room implementation based on
documentation and observed behavior.

## Architecture (Cargo workspace)

```
crates/
  scad-syntax/     logos lexer, recursive parser, lossless rowan CST, AST, lexical diagnostics, surgical CST edits; `edit`: placing, combining, copying statements and changing their numbers, finding them (`locate`)
  scad-customizer/ OpenSCAD Customizer parameter extraction, `.param` JSON export, value-to-literal formatting, `<stem>.json` presets
  scad-font/       font discovery (`fontdb` + Liberation Sans SIL OFL), `rustybuzz` shaping, `skrifa` metrics and 2D outlines
  scad-eval/       interpreter, lexical scopes + dynamic `$` variables, cross-run `SourceCache`, `Value::Object`, builtins
  scadr/           OpenSCAD-compatible CLI (`-o x.csg|x.echo|x.param|x.stl|x.off`, `-p`, `-P`, `-L`, `-D`, `--enable=...`, exit codes and diagnostics)
  manifold/        vendored Manifold v4.0.0, triangulator of v3.5.5 and Clipper2 2.0.1 + C++ no-exception shim; triangulation, original IDs, integer Clipper2
  geometry/        indexed f64 mesh, Aabb, volume/area, sharp edges, `topology` (faces and edges with their kind), `pick` (fast picking), `instance` (which copy of a shape, and its sides), CSG tree (`Node` with `source` + `root_call`) and `.csg` export
  mesher/          CSG tree → meshes with Manifold: OpenSCAD-identical tessellation, 2D on a 2^-27 grid, extrusions, text, import (STL/OFF/3MF, own SVG and DXF readers), triangle→source provenance with the chain of calls, `MeshCache` (3D `hull`/`minkowski` results kept across renders)
  mesh-io/         STL (binary/ASCII, OpenSCAD format), OFF and 3MF (with colors; own small ZIP module), reading and writing; later OBJ, SVG/DXF import
  render/          offscreen wgpu Scene (MSAA 4x, sRGB encode pass), Z-up OrbitCamera, picking rays, selection highlight, headless rendering → PNG (native only); builds for wasm32 (WebGPU/WebGL 2)
  viewer/          egui viewport widget (Scene + camera + mouse + picking rays, view cube `cube.rs`), shared by `app` and `web-viewer`
  web-viewer/      wasm32 cdylib: the viewer in a web page (`eframe` web, WebGPU → WebGL 2), JS API `WebViewer` (`load_stl`, `set_mesh`); `www/index.html`; empty on native
  ai/              (to do) Claude/Gemini providers, tools
  app/             egui UI: colors and buttons (`look.rs`), icons (`icons.rs`, SVG lines in `assets/icons`), ribbon, model tree (`tree.rs`), code editor (highlighting, live evaluation of the buffer), model panel, click on the model → code (selection), object tools (`tools/`, one module per tool), one undo history (`history.rs`), Customizer ("Parameters") panel + presets, viewport, status bar, persistent settings, icon/metadata (`build.rs`, `assets/`), in-app updater (`update.rs`)
third_party/       eframe and egui-wgpu 0.38.1 adapted to wgpu 31 (`[patch.crates-io]`), until egui supports it
installer/         Inno Setup script (`PromptSCAD.iss`: per-user install, optional `.scad` association, silent `/RELAUNCH` updates)
tools/
  compat-runner/   automatic parallel comparison with OpenSCAD Nightly's expected outputs (text, `--params`, `--geometry`, `--scadtest <library>`)
examples/          sample .scad files (+ STL generated with OpenSCAD)
tests/compat/      text suite (239 `.csg`/`.log` cases) + `params/` (17 `.param`/`.log` cases) + `geometry/` (121 cases with OpenSCAD mesh metrics)
```

Rendering notes:
- The scene is drawn into an offscreen texture (`Rgba8Unorm`, written through an
  `Rgba8UnormSrgb` view), then shown by egui as a native texture. The same path produces
  headless PNGs, which will also be the AI's "eyes".
- Redraw only when something changes (camera, size, style, mesh), unless the constant frame
  rate setting is on.
- Flat shading (per-face normal), `color()` colors per triangle (vertex color; translucent ones in
  a blended pass after the opaque model, like OpenSCAD), back faces in green (like OpenSCAD) to
  reveal defects, sharp edges > 25° drawn as lines.
- glam 0.34: projections live in `glam::camera::rh::{view, proj::directx}` (no longer on `Mat4`).
- egui 0.38: `App::ui(&mut self, ui, frame)`, panels with `egui::Panel::{top,left,…}`.

Principles:
- The engine (`scad-*`, `geometry`, `mesher`, `mesh-io`) does not depend on the UI.
- Every geometric node carries the span of the source code that produced it.
- Automatic code edits (modelling, AI) go through the lossless CST.

## Roadmap

1. [x] **Foundations** — toolchain, workspace, window with a wgpu viewer that loads/rotates an STL
2. [x] **Language** — parser, expressions, functions, modules, `echo`, tests vs OpenSCAD (**215/215 — 100%**)
3. [x] **First render** — 3D primitives, transformations, Manifold booleans, STL export (**99/100 geometry cases**)
4. [x] **Customizer** — parameters from `// [min:step:max]` comments, `.param` export (**17/17 — 100%**), sliders, `<stem>.json` presets (`-p`/`-P`), live debounced rendering, CST "Apply to file" (merged 2026-11-01)
5. [ ] **2D and advanced** — done in M3: extrude, offset, hull, minkowski, text, STL/OFF import, `.dat` surface; 3MF import/export (2026-11-28); SVG/DXF import and `linear_extrude` edge subdivision (2026-12-24). Missing: OBJ import, PNG surface, `dxf_dim`/`dxf_cross`, "octa" sphere with `$fn > 12`
6. [ ] **Compatibility** — BOSL2 regression tests **976/985 (99.1%)**, MCAD 35/36; missing: geometry on BOSL2 examples, corpus of real models
7. [ ] **AI** — Claude/Gemini panel with tool use
8. [x] **Direct modelling** — seven milestones, D1-D7, each with its own brief: `docs/direct-modeling.md`. Done: D1 (face and edge selection), D2 (object instances), D3 (code edits), D4 (object tools), D5 (push/pull), D6 (2D shapes and extrusion), D7 (fillets and chamfers)

## Status

- 2026-10-31: prerequisites installed and verified.
- 2026-10-31: **milestone 1 done.** egui app with wgpu viewport (RTX 5080 via Vulkan), STL
  opening (menu, drag & drop, command-line argument), binary/ASCII STL export, preset views,
  perspective/orthographic, grid/axes/edges, model info. Verified: headless rendering and GUI
  screenshot. To try by hand: mouse interaction.
- 2026-10-31: **milestone 2 done on branch `milestone-2-complete` (pending review).**
  Active crates: `scad-syntax` (logos lexer, lossless rowan parser, AST, lexical diagnostics),
  `scad-eval` (complete interpreter: lexical scopes + dynamic `$` variables, tail calls, list
  comprehensions, include/use, children, builtins, `Mt19937`, `Value::Object`, `.xyzw`/`.rgba`
  swizzles, `fontmetrics()`/`textmetrics()` with `skrifa` + `rustybuzz` + `fontdb` and the
  Liberation Sans SIL OFL font), `scadr` (CLI `scadr -o x.csg f.scad`, `--enable=...`, `-D`),
  `manifold` (Manifold v3.5.4 + C++ shim, 24 tests; integrated in M3), `tools/compat-runner` +
  `tests/compat`. Compatibility: **215/215 cases (100.0%)**, zero `clippy` warnings, zero
  `unsafe` in the language/interpreter crates. Detailed review report in
  `docs/milestone2-review.md`.
- 2026-10-31: **architectural improvements on branch `milestone-2-improvements`** (from
  `milestone-2-complete`): extracted the shared `scad-font` crate (with flattened 2D outline
  extraction ready for M5), bidirectional source mapping on `geometry::csg::Node` (`source` +
  `root_call` + `find_at_offset` + `Evaluator::resolve_source`), `SourceCache` reusable across
  runs with automatic invalidation on disk changes, standard library paths (`OPENSCADPATH` +
  `Documents/OpenSCAD/libraries`), `-L`, `-D var=expr` flags and `.echo` export in `scadr`,
  property/fuzz tests on live typing and uniform `cargo fmt --all` across the workspace. Review
  guide in `docs/milestone2-improvements-review.md`.
- 2026-10-31: **Claude's review done, both branches merged into `main`** (fast-forward).
  Independently verified: 215/215 cases, clean tests/clippy/fmt, no new `unsafe`, `tests/compat`
  and the runner's normalization untouched (genuine result). Fix applied: `-D` overrides are
  parsed once at startup as virtual sources (`-D name`), an invalid `-D` produces
  `WARNING: Ignoring invalid definition` instead of being silently ignored, and messages raised
  inside a `-D` point to the `-D` and not to the main file. Next step: milestone 3.
- 2026-10-31: user testing. Their `examples/porta_carte.scad` and `examples/separatore.scad`
  (a real project: offset, hull, linear_extrude, text+resize) produce output identical to
  OpenSCAD; added to the corpus as `model_porta_carte` / `model_separatore` (**217/217**).
  Reported flicker on an OLED monitor with G-Sync: added a **File → Settings** window with a
  constant (default) / on-demand "Frame rate", saved with eframe persistence in
  `%APPDATA%\promptscad\data\app.ron` (together with window and panels). Verified: when idle
  "constant" redraws continuously, "on demand" uses 0 CPU; loading and saving work. The flicker
  on the user's monitor is still to be confirmed by them.
- 2026-11-01: **milestone 3 done** (three parallel tracks, branches `m3-mesher` and `m3-export`
  in worktrees `C:\Software\wt-*`, merged into `main`).
  - `mesher`: vertex-for-vertex OpenSCAD-identical tessellation (primitives, 2D, extrusions,
    text, surface; face triangulation like OpenSCAD's tessellator), batched Manifold booleans,
    `!`/`#`/`%`, triangle→node provenance, cancellation, diagnostics with locations. Rules
    derived from the oracle are documented in the comments.
  - `scadr -o x.stl|x.off` with OpenSCAD's messages and exit codes; `stl` = ASCII like OpenSCAD.
  - Geometry harness `compat-runner --geometry`: **100 cases, 39 identical, 60 equivalent,
    1 failed** (`lex_scale_vector`: area +0.01%, subdivision rule with non-uniform scale not
    found).
  - App: opens `.scad` (also drag & drop), evaluation in a worker thread with cancellation,
    colored console, automatic reload when the file or its dependencies change, F5, framing only
    on first load, last valid geometry kept on error, `#` in transparent red and `%` in
    transparent grey, 2D results shown but not exportable.
  - Verified in the app with `porta_carte` (also in assembly mode with `%`) and `separatore`:
    correct geometry, 5636 triangles like OpenSCAD, 40–80 ms.
- 2026-11-01: cleanup. Removed the `C:\Software\wt-*` worktrees, the merged branches
  (`m3-*`, `milestone-2-*`), the agents' build folders and the contents of `out/`.
  **Detailed next steps in `docs/next-steps.md`** (self-contained brief for other agents,
  priority: milestone 4 Customizer).
- 2026-11-01: **published on GitHub** with README, GPL-3.0-or-later license, CI (fmt, clippy,
  tests, compatibility suites on `windows-latest`). All repository content translated to
  English, app UI included.
- 2026-11-01: **milestone 4 (Customizer) done on branch `m4-customizer`** (by Argon Gemini).
  Finished the repository-wide English translation (`ddff869`), added surgical rowan CST assignment
  literal rewriting (`scad_syntax::replace_assignment_value` / `replace_assignment_values`),
  created `scad-customizer` (OpenSCAD-compatible parameter extraction, range-adjustment warnings,
  `.param` JSON export, and `<stem>.json` presets), added `-o x.param` and `-p`/`-P` to `scadr`,
  added `compat-runner --params` + `tests/compat/params/` (**17/17 — 100%**), and built the
  desktop Customizer panel in `app` (tabs, sliders, spinboxes, dropdowns, checkboxes, text,
  1..=4D vectors, presets Save/Save as/Rename/Delete, 100 ms live debounce, reload preservation,
  per-file `eframe` persistence, "Apply to file", and configurable Right/Left panel side in
  Settings). Detailed review report in `docs/m4-customizer-review.md`.
- 2026-11-01: **Claude's review of `m4-customizer` done, merged into `main`.** Independently
  verified: fmt/clippy/tests clean, 217/217 text, 17/17 params (the expected `.param`/`.log`
  files were regenerated from OpenSCAD and are identical: genuine), 99/100 geometry, `-p`/`-P`
  STL identical to OpenSCAD's, panel checked in the app with `porta_carte`. Fixes applied (none
  of them lost data in tests, all could have for the user):
  - presets: an unreadable `<stem>.json` is reported and never overwritten (it used to be
    replaced by an empty file on "Save as"); numeric `fileFormatVersion` accepted; rename and
    "Save as" never replace another preset; delete asks for confirmation;
  - user files written atomically (`scad_customizer::write_file_atomic`);
  - parameters and modified values kept while the file has syntax errors;
  - "Apply to file" refuses to replace a value that changed on disk since it was read, and the
    model is re-rendered after applying;
  - number controls: no rounding of unannotated numbers (`wall = 1.2` stayed `1`), slider
    precision also from min/max/default, non-finite input ignored;
  - parser: a leading UTF-8 byte order mark is accepted like OpenSCAD (new case
    `lex_utf8_bom`, **218/218**).

- 2026-11-01: **project prepared for WebAssembly** (same branch), on the user's request (future web
  app with the 3D render). The UI stays egui/wgpu: it is already multi-platform (no Tauri).
  - New `viewer` crate (the viewport widget moved out of `app`) and `web-viewer` (wasm32: page,
    JS API `WebViewer.start/load_stl/set_mesh/load_demo/destroy`, drag & drop, "Open STL…").
  - `render`: the final sRGB encoding is now a separate pass, because WebGL 2 cannot create an
    sRGB view of a plain texture; desktop PNG output verified identical byte for byte.
    `headless` is native only.
  - `geometry::Mesh::from_flat`; `manifold` build script stops with a clear message on wasm32;
    `rust-toolchain.toml` adds the `wasm32-unknown-unknown` target; CI job `web` (Ubuntu):
    clippy for wasm32 on the portable crates + web viewer build.
  - Verified: web viewer in Chromium with WebGL 2 (SwiftShader) and WebGPU (demo STL, JS
    `set_mesh`); interpreter in wasm under Node (`porta_carte.scad`, same ECHOs). Not yet in
    the browser: `.scad` meshing (Manifold port, plan in `docs/web.md`).
- 2026-11-01: **click on the model → code (next-steps §3.1) on branch `claude/vibrant-rubin-sc5ljg`**
  (developed in a Linux cloud session).
  - `mesher`: `RenderOutput::source_paths`, the chain of nested instantiations behind every
    traced source (top-level statement › module calls › transformations › primitive); the same
    code reached through different calls gets separate entries.
  - `geometry`: `Mesh::raycast` (two-sided Möller–Trumbore, nearest hit) and `Aabb::hit_by_ray`.
  - `render`: `OrbitCamera::ray` (perspective and orthographic, checked against the projection
    matrix), `Scene::pick_ray`, `Scene::set_selection` (blue layer drawn over the model's own
    faces, under the edges); GPU test `crates/render/tests/selection.rs` (skipped without an
    adapter).
  - `app`: new `selection` module. A click selects the primitive under the cursor; the model
    panel shows the chain of calls (click a link to select a whole module call), file, lines,
    code excerpt and highlighted triangle count; every triangle produced through the selected
    code is highlighted. Esc or a click beside the model clears it. The selection survives
    re-renders of unchanged code (e.g. Customizer changes). STL files: a message explains that
    they carry no code.
  - Verified: fmt/clippy/tests clean, 218/218 text, 17/17 params, geometry unchanged (39/60/1);
    the app was driven under Xvfb with Mesa lavapipe on `porta_carte.scad` (selection, chain
    levels, Customizer change keeping the selection, Esc, click beside the model).
- 2026-11-06: the user verified click → code on Windows; branch `claude/vibrant-rubin-sc5ljg`
  (WebAssembly preparation + click → code) merged into `main` (fast-forward).
- 2026-11-06: **integrated editor (next-steps §3.2) on branch `editor`.** New
  `crates/app/src/editor.rs`: code panel colored by our lexer, line numbers, underlined parse
  errors, Ctrl+S, unsaved-changes question (open/quit), "changed on disk" bar. The buffer is what
  gets evaluated (live after a 300 ms pause, can be turned off in Settings → Editor); the
  Customizer reads the buffer and "Apply to file" edits it; click on the model → code in blue in
  the editor, cursor moved there. BOM/CRLF preserved, non-UTF-8 files read-only. Verified:
  fmt/clippy/tests clean (new unit tests for encoding, highlighting, errors). Verified by the user in the
  app on Windows the same day; merged into `main` (fast-forward).
- 2026-11-06: **cursor in the editor → model on branch `editor-cursor`**: moving the cursor
  selects the innermost code under it (`selection::Provenance::select_at`), shown in blue on the
  model, in the editor and in the model panel. Verified: fmt/clippy/tests clean (new unit test)
  and by the user in the app on Windows; merged into `main` (fast-forward).
- 2026-11-06: **milestone 6 started on branch `m6-libraries`** (on the user's work PC, see
  "Development environment"). BOSL2 and MCAD cloned in `D:\Software\Personal\OpenSCAD-libraries`;
  `compat-runner --scadtest <library>` runs a library's `openscad-test` regression tests.
  BOSL2 from 64.4% to **976/985 (99.1%)**, MCAD 35/36, text suite 236/236 (18 new cases, one per
  behavior fixed), geometry 40/60/1 (new case: repeated polyhedron points). Details and remaining
  differences in `docs/next-steps.md` §3.5. About twice as fast as OpenSCAD on BOSL2 models.
  The direct modeling ideas discussed with the user are in `docs/next-steps.md` §3.7.
- 2026-11-28: **3MF export on branch `m5-3mf-export`** (home PC). `mesh-io`: `write_3mf` /
  `read_3mf` on its own small ZIP module (`miniz_oxide`, `crc32fast`, `roxmltree`), slicer files
  with production-extension parts readable. `mesher`: every traced source records the outermost
  `color()` (`RenderOutput::source_colors`, `triangle_colors()`), as OpenSCAD's 3MF export does.
  `scadr -o x.3mf` with OpenSCAD's `Invalid color in 3MF export` warning; app: File → Export 3MF…
  (Ctrl+Shift+E), opens `.3mf`, exports written atomically; `import("x.3mf")` identical to OpenSCAD
  (unit ignored, 32-bit coordinates; 2 new geometry cases, **42/60/1**). Our 3MF files were read
  back by OpenSCAD (lib3mf) with the same triangle counts, including `porta_carte` (48 KB vs
  216 KB binary STL). Deliberate differences from OpenSCAD (opaque colors, cut faces not green):
  `docs/openscad-behavior.md` §16.6b. Verified by the user in their slicer the same day; merged into `main`
  (fast-forward).
- 2026-11-28: **distribution, installer and in-app update on branch `release-installer`** (next-steps §3.6).
  - App icon (`crates/app/assets/icon.png` + `icon.ico` generated by `generate_icon.ps1`) and Windows
    resource metadata (`crates/app/build.rs` via `winresource`), window icon via `ViewportBuilder::with_icon`,
    single `APP_NAME` constant.
  - Per-user Inno Setup installer (`installer/PromptSCAD.iss`, `PrivilegesRequired=lowest`, fixed `AppId`,
    optional desktop icon and `HKCU` `.scad` association, silent `/RELAUNCH` update path).
  - In-app updater (`crates/app/src/update.rs` with `ureq` + rustls, `semver`, `sha2`): 24 h startup check
    toggleable in Settings (`#[serde(default)]` backwards-compatible), non-blocking notice banner, status-bar
    download progress + Cancel, SHA-256 verification against `SHA256SUMS.txt`, `AfterUnsaved` guard reuse,
    Help menu ("Check for updates…", "About PromptSCAD").
  - GitHub Release workflow (`.github/workflows/release.yml`) for `v*` tags and `workflow_dispatch` dry-runs;
    documentation in `docs/release.md`, `README.md`, and `docs/release-installer-review.md`.
  - Claude's review: no `/FORCECLOSEAPPLICATIONS` (it would kill another window with unsaved work);
    the installer waits for the updating app (`/WAITPID`) instead; update URL override only in debug
    builds; HTTPS and plain-file-name checks on downloads. Installer tested locally (install, silent
    update, blocked update, uninstall). Merged into `main`; version bumped to **0.2.0** and tagged
    `v0.2.0`, the first GitHub release (cut with `docs/release.md`).
- 2026-11-28: **`color()` colors in the viewport on branch `viewport-colors`.** `render`:
  `LayerMesh::colors` (sRGB + opacity per triangle) become vertex colors; channels clamped like
  OpenSCAD's display, invalid colors show the default yellow, translucent triangles drawn in a
  blended pass after the opaque model (their inside darker, opaque back faces still green). App:
  colors from `RenderOutput::triangle_colors` (`app::viewport_colors`); `--render-png` now also
  takes `.scad` and `.3mf` files (same layers and colors as the window). New GPU test
  `crates/render/tests/colors.rs`. Compared with OpenSCAD's own PNG of the same model.
- 2026-11-28: **evaluation messages underlined in the editor (same branch, next-steps §3.2).**
  `scad_eval::Message` gained `span` (the code a message is about); the worker turns messages of
  the interpreter and mesher about the open file into `editor::CodeMark`s, which the editor
  underlines (warnings orange, errors red), lists above the code and shows in the line numbers,
  only while the text is the evaluated one. Parse errors stay the editor's own. Unit tests in
  `worker.rs` and `editor.rs`; text suite still 236/236. Not yet looked at in the window.
- 2026-11-28: **geometry of BOSL2's documentation examples on branch `m6-bosl2-geometry`**
  (delegated to Gemini 4 Hydrogen via `agy`, which stopped on its quota; reviewed and finished by
  Claude). `compat-runner --scadexamples <LIBRARY>` extracts the `// Example` blocks (2D ones
  wrapped in `linear_extrude`) and compares them with OpenSCAD: 2,597 examples, **89.5% → 94.3%**
  exact or equivalent, message differences 177 → 2. Fixes in `mesher` (`linear_extrude` edge
  budget, `difference()` conversion, orientation repair, quad diagonal with a tie tolerance added
  by Claude, Delaunay refinement of convex faces, partial `rotate_extrude` at x <= 0),
  `geometry::trig` (shared degree trigonometry), `text(em)`, Liberation Mono/Serif. Text 238/238,
  params 17/17, geometry 51/60/1, BOSL2 tests 1021/1025 (current clone), MCAD unchanged. Details
  and open points in `docs/m6-bosl2-geometry-review.md`. Libraries on this PC:
  `C:\Software\OpenSCAD-libraries\{BOSL2,MCAD}`.
- 2026-11-29: `viewport-colors` and `m6-bosl2-geometry` merged into `main` (fast-forward) without
  a prior try in the app, on the user's request; version bumped to **0.2.1** and tagged `v0.2.1`
  (the user can test the in-app update from an installed v0.2.0).
- 2026-12-24: **SVG and DXF import on branch `m5-svg-dxf-import`** (on the user's laptop, see
  "Development environment"). `mesher`: own readers `svg.rs` (on `roxmltree`) and `dxf.rs`, with the
  rules observed on about 600 probe files run through OpenSCAD (`docs/openscad-behavior.md` §16.6c-d);
  `import()` gained `id`, `layer`, `dpi`, `center`, `origin`, `scale`. `manifold`: `clipper::stroke` (open
  path offsetting) in the shim. `linear_extrude` edge subdivision rule found (§16.6e): `lex_scale_vector`
  passes, no geometry case fails any more. App: imported files are watched too (automatic reload when a
  drawing changes). Not read, like OpenSCAD: SVG text and style sheets, DXF `POLYLINE`/`SPLINE`/`TEXT` and
  bulges. Open: DXF outlines where more than two segments meet at a point. Text 239/239, params
  17/17, geometry **117 cases: 51 exact, 66 equivalent, 0 failed**. (The 51/60/1 noted above for `m6-bosl2-geometry` was 51/58/1: 110 cases.)
  Three twisted extrusions of `crates/mesher/tests/fixtures/openscad.tsv`, recorded with 2026.10.22,
  were recorded again with 2026.12.22 on the user's decision: OpenSCAD seems to have changed its rule
  in between, and we follow the newer version (§16.6e).
- 2026-12-24: **dependencies updated on branch `deps-update`** (from `m5-svg-dxf-import`): every crate to its
  latest version (`egui`/`eframe` 0.38, `rfd` 0.18, `skrifa` 0.50, `wgpu` 31), Manifold 3.5.4 → **4.0.0**.
  - Manifold 4: `shim.cpp` ported to the new C API; it keeps the 3.x behaviour where 4.0 changed it silently
    (finest precision, degenerate triangles removed, divisions of partial revolves). Clipper2 (same version) is
    now built on its own. Volumes and areas unchanged on 195 solids of the test corpus; faces are split along
    other diagonals, so 8 geometry cases went from exact to equivalent, and fixture `inter` is approximate.
  - `Manifold::minkowski_sum` 4.0.0 is 20-80 times slower with OpenSCAD's spheres: `mesher` sweeps the convex
    operand itself (`sweep_convex`). This also fixes a wrong result we had: extra material when the convex
    shape does not contain the origin (new case `mink_shape_off_origin`).
  - wgpu 31: adapted copies of `eframe` and `egui-wgpu` in `third_party/`.
  - Editor: the line numbers covered the first characters of every line (the left margin was ignored); fixed.
  - Verified: 241 tests, clippy (also wasm32), web viewer build, text 239/239, params 17/17, geometry 118 cases
    (43 exact, 75 equivalent, 0 failed), window looked at on the laptop (Intel GPU, Vulkan).
- 2026-12-24: `deps-update` (with `m5-svg-dxf-import`) merged into `main` and pushed; CI green. The user tried the app.
- 2026-12-24: **Manifold 4 checked on BOSL2, on branch `openscad-triangulator`** (laptop; BOSL2 clone of 2026-12-18,
  OpenSCAD 2026.12.22). Regression tests 1041/1046, same with both kernels. Documentation examples (2,622):
  90.4% exact or equivalent with Manifold 3.5.4, 89.8% with 4.0 (89.9% without two timeouts
  due only to the loaded PC: 20 s with every engine when run alone).
  - Faces are triangulated again with **Manifold 3.5.5's ear clipper** (`vendor/manifold-3.5-triangulator`,
    `shim/triangulate.cpp`): that of 4.0 picks other diagonals, which changed the volume of curved faces
    (`nurbs__080`). Follow OpenSCAD's version for it.
  - Accepted difference: 4.0 merges solids whose gap is only rounding (below about 1e-12 of their size), where
    3.5 and OpenSCAD keep two touching shells with a double wall. Same volume, smaller area. This
    explains most of the 20 examples that fail only with 4.0 (checked on two cubes at decreasing distances; the
    examples were judged from their metrics, not one by one). `vnf__089` is a deliberately invalid solid.
  - Not triaged: the 58 `nurbs` failures (new in the BOSL2 clone), present with both kernels.
  - Version bumped to **0.3.0**.
- 2026-12-24: **v0.3.0 released** (`openscad-triangulator` merged into `main`, tag `v0.3.0`). The GitHub Actions were
  then moved to their Node.js 24 versions; those used only by the release workflow run for the first time at the next release.
- 2026-12-25: the user chose direct modelling before the AI panel. Roadmap and briefs in `docs/direct-modeling.md`.
- 2026-12-25: **direct modelling D1, D2 and D3** written by three parallel sessions that never compiled (user's rule: no
  builds in the delegated sessions, only one at low priority in the reviewing one), then reviewed, compiled and tested here.
  - D1: Code / Face / Edge selection in the viewport (keys 1, 2, 3), highlight under the mouse, measures, Shift+click for distance
    and angle. D2: `RenderOutput::instances` / `triangle_instances`. D3: `scad_syntax` edits as lists of `TextEdit`.
  - Fixed in review: one compile error; removing a call failed with a `//` comment in CRLF files; faces are split by object
    instance, so touching copies of a loop stay separate; roundings rounded twice are recognized as cylinders.
  - Verified: tests of the changed crates, clippy (also wasm32), text 239/239, params 17/17, geometry 45 exact, 73 equivalent, 0 failed.
    On 500,000 triangles: 0.01 ms per mouse move, 8 s for the first analysis (in a background thread). **Not yet
    tried with the mouse in the window** (checklist in `docs/dm-1-review.md`).
- 2026-12-25: **direct modelling D4 (object tools)**, written by a session that never compiled, reviewed and tested here:
  insert, move, rotate, scale, mirror, duplicate, combine, delete (`crates/app/src/tools/`), with handles, preview, a question when
  several copies change, one undo history (`history.rs`), selection kept after changes, File → New. It compiled and passed as
  delivered; the review added a test that drives the handles with a simulated mouse on the GPU (dev-dependency `pollster`).
  Verified: 357 tests, clippy (also wasm32), web build, text 239/239, params 17/17, geometry 45 exact, 73 equivalent, 0 failed.
  Not yet tried by hand (checklist in `docs/dm-4-review.md`).
- 2026-12-25: **direct modelling D5 (push/pull a face)**, same method: `tools/push_pull.rs` changes the size that decides where the face is
  (at its variable, moving the object when the opposite side must stay), or adds/cuts a `linear_extrude` of the outline
  (`tools/outline.rs`, reusable by D6). It compiled as delivered; only two tests needed a fix. Not yet tried by hand (`docs/dm-5-review.md`).
- 2026-12-25: **direct modelling D7 (fillets and chamfers)**: the delegated session stopped on its usage limit with the code written; merged,
  completed with tests and fixed here. `tools/fillet/`: straight and round edges, outer and inner, spherical box corners, `offset()` for
  extrusions, with helper modules in plain OpenSCAD added to the user's file. Volumes checked against exact formulas, and 59 generated files
  against OpenSCAD (all exact or equivalent; three are geometry cases now, 121 in all). Not yet tried by hand (`docs/dm-7-review.md`).
- 2026-12-25: **direct modelling D6 (2D shapes and extrusion)** on branch `claude/peaceful-volhard-fa0a9d`: Sketch (K) draws on a face or the
  ground and extrudes or cuts; 2D results are traced to their code (`mesher/src/flat.rs`), so they can be selected, and Extrude (E) makes them
  solid; Edit drawing (G) changes squares, circles and polygon points, also inside extrusions (`RenderOutput::drawings`). Verified: 441 tests,
  clippy (also wasm32), text 239/239, params 17/17, geometry 45 exact, 76 equivalent, 0 failed. Not yet tried by hand (`docs/dm-6-review.md`).
- 2026-12-25: **D6 read again and merged; first try of D4, D5 and D7 with the real mouse**, on a box in the window: push/pull, fillets, chamfer,
  inserting a cylinder, undo work. Fixed: Shift+click missed Shift when it was let go with the button (`viewer::shift_at_click`); needle triangles
  drawn as creases (`Mesh::feature_edges`); a dragged fillet radius was forgotten; the toolbar changed height with the selection mode; the side
  panels left no room to the 3D view in a narrow window (`most_width`). Verified: 444 tests, clippy (also wasm32), web build, text 239/239,
  params 17/17, geometry 45 exact, 76 equivalent, 0 failed. Still to try by hand: the drags of the D4 tools, D6, `porta_carte`, round edges.
- 2026-12-25: second try with the mouse, stopped by the user after the drag of Move, whose preview follows the mouse. Fixed: the preview of a change
  let its far sides show through and flickered on the faces it lies on (`LayerKind::Preview`, `Scene::set_preview`: opaque, with depth); in a narrow
  window the text of the model panel was cut (`info_row`, `MODEL_MIN`) and the title of the parameters was under its buttons. 446 tests, all checks
  clean, suites unchanged. The fixes were checked by tests, not in the window.
- 2026-12-26: **third try with the mouse: the tools of D4-D7 except Extrude**, on copies: move, rotate, scale, mirror, duplicate, difference, a rectangle drawn
  on a face and extruded, a circle cut through all, Edit drawing, a fillet on the rim of a hole, push/pull in `porta_carte`. All gave the right code
  (OpenSCAD makes the same solids from the saved files) and the fixes above look right in the window. Fixed: "+ 0" after a size
  that does not change yet, and the hint about measuring while a tool uses Shift for something else. Known limit: the preview of an object is made of the
  part that can be seen in the result, so one that is half inside another looks cut off until the change is applied. Not tried by hand:
  Esc during a drag (tested automatically), polygons, Extrude (E) on 2D files, "Round all N vertical edges", Intersection.
- 2026-12-26: **version 0.4.0**: the first with direct modelling. README updated (tools, keys, current numbers).
- 2026-12-26: **slow results kept, on branch `mesher-cache`**: `mesher::MeshCache` keeps the solids of 3D `hull()` and `minkowski()`, for identical copies in a
  model (also in `scadr`) and across renders in the app (the worker owns it). The key is a 128-bit hash of the subtree's content (`cache.rs`), not of
  its meshes, so results are the same down to the triangles; every copy still gets its own provenance. Not kept: subtrees with `import()`/`surface()`,
  results with messages, 2D. At most 1,000,000 triangles, the least recently used go first. Measured in release: 36 equal `minkowski` 1.08 → 0.31 s
  in `scadr`; a second render after a change elsewhere 628 → 24 ms on a model of rounded pierced plates. **Little or no gain on `porta_carte` and
  `separatore`**: their time is in booleans, extrusions and 2D. Verified: 454 tests, clippy, text 239/239, params 17/17, geometry 45 exact, 76
  equivalent, 0 failed; the 121 geometry cases and 10 other models give the same files as before, byte for byte. Not tried in the window.
- 2026-12-26: **new layout and icons (developed on branch `mesher-cache`)**. Top bar (menus, file commands, panel switches), ribbon (Solids, Sketch, Modify, Transform,
  Export; without names in a narrow window), left panel with Model (tree of the objects, click = select) and Code, right panel with Properties and
  Parameters, on the 3D view the selection bar, the view cube (faces, edges, corners, drag to orbit) and the settings of the tool in use; console closed until
  needed. Settings → colors of the system, light or dark. Box, Cylinder and Sphere are three tools now. New icons: add an SVG made of `path`, `rect`,
  `circle` or `ellipse` (24×24, `class="accent"` for the colored parts) and a line in `icons.rs`. The first view fits narrow windows too.
  Rows of the tree in a branch of an `if` that is not taken are dimmed (`Provenance::evaluated`). Box, Cylinder and Sphere show the solid before inserting it.
  Verified: 152 tests of the app, 6 of the viewer, clippy (also wasm32), text 239/239, params 17/17, geometry 45 exact, 76 equivalent, 0 failed. Seen in the
  window: dark and light, narrow and wide, tree, code, parameters, console, inserting a box, welcome card. Tested only with a simulated mouse: view cube and
  buttons at the end of the top bar. Not looked at: the settings window, the cards of the other tools.
- 2026-12-26: **face and edge analysis up to ten times faster on models with fine spheres (on branch `mesher-cache`)**. `geometry::topology` followed every strip of a
  sphere again from each of its sides, looking for cylinders. Now a failed search also rules out the nearest eighth of what it followed
  (`RETRY_SPACING`; a quarter already loses small roundings in `separatore`), and the pass for three-sided cylinders looks only where it can find something new.
  218,000 triangles with `$fn=400` spheres: 42 → 4-5 s; 117,000: 27 → about 2 s; models without fine curved surfaces take the same time as before.
  Same faces and edges, compared with the old code on 175 models, with and without object labels (127 from the tests, examples and heavy models, 48 random).
  Verified: 472 tests, text 239/239, params 17/17, geometry 45 exact, 76 equivalent, 0 failed; clippy clean except three `clone()` in the tests of
  `viewer/src/cube.rs` (new layout). Not tried in the window.
- 2026-12-26: **`color()` was not shown in the window**, and was missing from the 3MF files exported by the app (since the colors were added, v0.2.1 to
  v0.4.0; `--render-png` and `scadr` were right): `Provenance::take` emptied the data `RenderOutput::triangle_colors` reads afterwards. Fixed, with a test.
- 2026-12-26: **GitHub page redone**: README with pictures of the app in the dark and light theme (`docs/images`), new example `examples/desk_organizer.scad` (same
  mesh size as OpenSCAD's). To take the pictures again: that example, window of 1680×1050 physical pixels, Code and Parameters tabs.
- 2026-12-26: **renamed to PromptSCAD, version 0.5.0** (before: OpenSCAD-Rust). Settings are copied once from `%APPDATA%\openscad-rust`
  to `%APPDATA%\promptscad` (`main.rs::keep_old_settings`); the installer updates in the old folder, removes the old exe and shortcuts, and makes
  the old `.scad` type open the new app. Variable for update tests: `PROMPTSCAD_UPDATE_URL`.
- 2026-12-26: **the window no longer stops while a large model is prepared for display**. Vertices and outlines (`Mesh::feature_edges`) are computed where the model
  is, in the worker or in the thread that reads STL/OFF/3MF files (`render::PreparedLayer`); the interface only copies them to the GPU (`Scene::set_prepared`).
  On the interface thread, in release on the laptop: 241 → 3.5 ms with 218,000 triangles, 115 → 1.7 ms with 104,000, 4.6 → 0.1 ms for `separatore`. The model
  does not appear sooner. Still on the interface thread: outlines of the preview of a tool (`tools::sharp_edges`), only as large as the object.
  Verified: 476 tests, clippy (also wasm32), text 239/239, params 17/17, geometry 45 exact, 76 equivalent, 0 failed; four `--render-png` pictures identical
  byte for byte; `color()`, `#`, `%` and an STL looked at in the window.

## Notes for the next milestones

- `SourceCache` uses `Rc<RefCell>` and is not `Send`: in the app evaluation runs in a dedicated
  worker thread that owns the cache (do not share it across threads).
- `SourceCache` covers `include`/`use`; the main file is always re-parsed (in the app it will
  come from the editor buffer, not from disk).
- Show models with `Viewport::set_prepared`, preparing the layers in a thread; `set_layers` does both at once (web viewer, PNG, tests).
- `text()` is already meshed by the mesher through `scad-font` (vertices identical to OpenSCAD).
- `RenderOutput::triangle_sources` + `sources` + `source_paths` give the provenance of every
  triangle; the app turns them into `selection::Provenance` in the worker (where the source texts
  live). Planar (2D) results are traced too, approximately where united shapes overlap.
- The workspace also builds and tests on Linux (cloud sessions): `apt-get install
  mesa-vulkan-drivers` gives a software Vulkan adapter (lavapipe) for the GPU tests, and the app
  runs under `Xvfb` (needs `libxkbcommon-x11-0`; `xdotool` drives it).
- WebAssembly rules and plan in `docs/web.md`: no threads, blocking waits, `Instant` or
  `SystemTime::now()` in the portable crates; file access must fail gracefully; rendering must
  respect WebGL 2 limits. CI checks them with clippy for wasm32.
- The mesher recomputes everything at every reload (40–80 ms on the user's models; M4 measured 39–85 ms per change,
  315 ms for the `taratura` mode), except the results in `MeshCache`. Booleans are not kept: their triangles come from
  several objects, whose original IDs would have to be mapped to those of the new render.
- `-D` overrides are the basis for Customizer values (M4): same semantics as OpenSCAD (an
  assignment appended at the end of the file → replaces the expression at its original
  position).
- The user's models (`examples/*.scad` and their copies in `tests/compat`) keep their Italian
  names and comments: they are the user's files and test data, not documentation.

## Commands

```powershell
cargo run -p app                                   # start the app
cargo run -p app -- examples\supporto.stl          # open a file
cargo run -p app -- --render-png in.scad out\x.png 1280x800  # snapshot without a window (.scad/.stl/.3mf)
cargo test --workspace
cargo build -p scadr; cargo run -p compat-runner                 # text suite vs OpenSCAD
cargo run -p compat-runner -- --params                           # Customizer .param suite vs OpenSCAD
cargo run -p compat-runner -- --geometry -v                      # geometry suite vs OpenSCAD
.\target\debug\scadr.exe -o out\x.stl in.scad          # STL export (ASCII like OpenSCAD; binstl for binary)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo build --release --target wasm32-unknown-unknown -p web-viewer   # web viewer (see crates/web-viewer/README.md)
wasm-bindgen --target web --out-dir crates/web-viewer/www/pkg target/wasm32-unknown-unknown/release/web_viewer.wasm
& 'C:\Program Files\OpenSCAD (Nightly)\openscad.exe' --backend=manifold -o out.stl in.scad  # oracle
```

The `out/` folder is ignored by git: use it for temporary output.

## Development environment

- Two PCs. Since 2026-11-06 the user also works on a work PC (`SWA-CAPRIATI`, documents
  folder on a company OneDrive: keep libraries and outputs off it). There OpenSCAD Nightly
  **2026.10.31** was installed with `winget install OpenSCAD.OpenSCAD.Nightly` (same path,
  `openscad.com` is the console binary); its output matches the 2026.10.22 expected files
  except `version()`, so expected files must not be regenerated wholesale (use `--filter`).
  Libraries: `D:\Software\Personal\OpenSCAD-libraries\{BOSL2,MCAD}` (git clones).
  The `Remove-Item` PowerShell cmdlet is blocked on paths under `C:\Program…`-like prefixes by
  the session sandbox: delete scratch files with Bash `rm`.
- Third PC, the user's laptop (`IVAN-LAPTOP`, Windows 11 Home, 6 logical CPUs), set up on 2026-12-24:
  Rust 1.99.1, VS Build Tools 2022, CMake 4.5.2, Python 3.15, OpenSCAD Nightly **2026.12.22** (same path).
  It only has Visual Studio 2022, and the `gh` CLI. A first full build takes 5-10 minutes. Libraries: `D:\Software\OpenSCAD-libraries\{BOSL2,MCAD}`.
  The recorded expected files come from 2026.10.22: add new cases with `--filter` only.
- Windows 11 Pro, PowerShell 5.1 shell.
- GPU: NVIDIA GeForce RTX 5080 + integrated AMD Radeon.
- Rust 1.99.1 stable, `x86_64-pc-windows-msvc` toolchain (clippy, rustfmt included).
- VS Build Tools 2022 in `C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools`.
- Git 2.56, CMake 4.4.4 (winget package, on the user PATH). No `gh` CLI; GitHub Desktop is
  installed.
- LLVM in `C:\Program Files\LLVM` (not on the PATH); user `LIBCLANG_PATH` =
  `C:\Program Files\LLVM\bin` (currently unused: no crate uses bindgen).
- OpenSCAD Nightly 2026.10.22 (test oracle):
  `C:\Program Files\OpenSCAD (Nightly)\openscad.exe` (not on the PATH).
  An old OpenSCAD 2021.01 also exists in `C:\Program Files\OpenSCAD` (preinstalled, do not use).
- Shells opened before an installation do not see the new PATH: reopen them or reload
  `$env:Path` from the registry.
- Since 2026-11-06 the `cmake` crate picks Visual Studio 2026 (now installed), which clashes with
  the Manifold build cache made with 2022: build with `$env:CMAKE_GENERATOR = 'Visual Studio 17
  2022'` (or delete `target\debug\build\manifold-*`). Not set in `.cargo/config.toml`, so Linux
  builds are unaffected.
