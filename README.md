<div align="center">

<img src="crates/app/assets/icon.png" width="96" alt="">

# PromptSCAD

**Parametric 3D modelling with OpenSCAD code and with the mouse, in one fast desktop app.**

[![CI](https://github.com/paulkada-coding/PromptSCAD/actions/workflows/ci.yml/badge.svg)](https://github.com/paulkada-coding/PromptSCAD/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/paulkada-coding/PromptSCAD)](https://github.com/paulkada-coding/PromptSCAD/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

[**Download for Windows**](https://github.com/paulkada-coding/PromptSCAD/releases/latest) ·
[Features](#features) · [Compatibility](#compatibility) · [Command line](#command-line-scadr) · [Build](#build-and-run) · [Roadmap](#roadmap)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/app-dark.png">
  <img src="docs/images/app-light.png" alt="The app with the code of a desk organizer on the left, the 3D model in the middle and its parameters on the right">
</picture>

</div>

PromptSCAD opens your `.scad` files, shows them on the GPU and exports them for 3D printing. Its OpenSCAD engine is
**written from scratch in Rust**: OpenSCAD does not need to be installed.

- **Code and mouse together.** Push a face, move an object or round an edge: the app changes the OpenSCAD code for you, and keeps
  your comments and variables.
- **Every part knows its code.** Click on the model to find the line that made it; move the cursor in the code to see it on the model.
- **Checked against OpenSCAD.** Messages, numbers and solids are compared automatically with OpenSCAD's on hundreds of cases.
- **Fast.** Booleans with [Manifold](https://github.com/elalish/manifold), drawing with Vulkan or DirectX 12, and a live preview while
  you type or drag a slider.

> **Early development.** The language, the 3D view, the parameters and the modelling tools work; an AI assistant is planned.
> The app was called OpenSCAD-Rust up to version 0.4.0: installed copies update to the new name by themselves, with their settings.

## Features

### Model with the mouse

![The Move tool on the two pen cups, with the model tree on the left and the selected code on the right](docs/images/move-tool.png)

- Laid out like a CAD program: a ribbon with the tools, the model as a tree, properties and measures, a view cube, dark and light colors.
- Insert boxes, cylinders and spheres; move, rotate, scale, mirror, duplicate, combine and delete objects.
- Push or pull a face, round or chamfer edges, draw rectangles, circles and polygons on a face and extrude or cut them.
- Sizes held by variables change at the variable, the rest of the file stays as it was, and everything can be undone.

### Write code

- Editor with syntax colors, live evaluation while you type, and errors and warnings underlined.
- Prefer your own editor? The model reloads when the file, its libraries or the files it imports change on disk.
- Click on the model to see the code behind it, with the whole chain of calls: statement › modules › primitive.
- Console with OpenSCAD's messages (`ECHO`, `WARNING`, `ERROR`) and where they come from.

### Change the parameters

- OpenSCAD's Customizer: the parameters annotated in the file (`// [min:step:max]`, dropdowns, `/* [Group] */`, captions) become
  sliders, fields, dropdowns and checkboxes, and the model follows while you drag.
- Presets are saved in the same `<model>.json` file as OpenSCAD's; "Apply to file" writes the values into the code.

### Print and share

- Exports 3MF for slicers, in millimeters and with the colors of `color()`, and STL, binary or ASCII. Opens `.scad`, `.stl` and `.3mf` files.
- The 3D viewer also runs in a web page (WebAssembly, WebGPU or WebGL 2), with a JavaScript API: see
  [crates/web-viewer](crates/web-viewer/README.md). It shows meshes; making them from `.scad` files in the browser is
  [still to come](docs/web.md).

<details>
<summary><b>What of the OpenSCAD language is supported</b></summary>

**Language.** Expressions, functions and modules, `let`, list comprehensions, deep recursion,
`include`/`use`, `children()`, special variables `$fn`/`$fa`/`$fs` and dynamic `$` variables,
almost all builtin functions, `echo`/`assert`, `text()` with bundled fonts,
`fontmetrics()`/`textmetrics()`, `object()`, libraries from `OPENSCADPATH` and
`Documents\OpenSCAD\libraries`.

**Geometry.** 2D and 3D primitives tessellated exactly like OpenSCAD, transformations, `union` /
`difference` / `intersection`, `hull`, `minkowski`, `offset`, `linear_extrude`,
`rotate_extrude`, `projection`, `text`, `import` of STL/OFF/3MF and of SVG/DXF drawings, `surface` from `.dat` files, the
`!`, `#`, `%`, `*` modifiers.

**Not yet.** `import` of OBJ, `surface` from PNG images, `dxf_dim` and `dxf_cross`.

</details>

## Download

Pre-built Windows binaries are published on the [GitHub Releases](https://github.com/paulkada-coding/PromptSCAD/releases) page (Windows 10 and 11):

- **Installer (`PromptSCAD-<version>-setup.exe`)** — recommended. Installs per user into `%LOCALAPPDATA%\Programs\PromptSCAD` without administrator rights, adds a Start menu shortcut (desktop shortcut and `.scad` file association are optional), includes `scadr.exe`, and supports one-click in-app updates.
- **Portable ZIP (`PromptSCAD-<version>-portable.zip`)** — extract anywhere and run `PromptSCAD.exe` (`scadr.exe` is included). Portable copies notify you when a new version is out and link to the Releases page.
- **Checksums (`SHA256SUMS.txt`)** — SHA-256 digests for both packages.

> **Note (Windows SmartScreen):** The executables and installer are not code-signed yet. On first run, Windows may show *"Windows protected your PC"*; click **More info → Run anyway**.

Then open one of the [examples](examples), such as [`desk_organizer.scad`](examples/desk_organizer.scad), the model in the pictures.

## Keyboard and mouse

| Key | Action |
|---|---|
| `Ctrl+O` | Open file |
| `Ctrl+Shift+E` | Export 3MF |
| `Ctrl+E` | Export STL |
| `F5` | Reload |
| `F` | Frame the model |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `1` / `2` / `3` | Select objects / faces / edges |
| `M` / `R` / `S` / `D` / `Del` | Move / rotate / scale / duplicate / delete |
| `P` | Push or pull a face |
| `K` / `E` / `G` | Sketch on a face / extrude a 2D shape / edit a drawing |
| `Esc` | One step back, or clear the selection |
| Left / right (or middle) mouse / wheel | Rotate / pan / zoom |

## Compatibility

| Suite | Cases | Result |
|---|---|---|
| Text (messages + CSG tree, byte for byte) | 239 | **239/239** identical |
| Customizer (`.param` export, presets, messages) | 17 | **17/17** identical |
| Geometry (volume, area, bounding box, mesh vertices) | 121 | 45 identical, 76 equivalent |
| [BOSL2](https://github.com/BelfrySCAD/BOSL2) regression tests (messages + CSG tree) | 1046 | **1041/1046** identical (99.5%) |

"Equivalent" solids have the same volume, area and bounding box, with flat faces split into other
triangles. Of the 5 BOSL2 tests not counted as identical, two differ only in rounding (or the sign of a zero), one
in a line number of a trace message, one (`test_ring_hook`) has two more polyhedra in the tree, still to be investigated, and
one has no expected result. On BOSL2 models the engine is about twice as fast as OpenSCAD.

## Command line (`scadr`)

```powershell
scadr -o model.stl model.scad                    # ASCII STL (like OpenSCAD)
scadr -o model.stl --export-format binstl model.scad
scadr -o model.off model.scad
scadr -o model.3mf model.scad                    # 3MF with the colors of color()
scadr -o model.csg model.scad                    # CSG tree
scadr -o model.echo model.scad                   # messages only
scadr -D "width=40" -D "label=\"hello\"" -o out.stl model.scad
scadr -o model.param model.scad                  # Customizer parameters as JSON
scadr -p model.json -P "big box" -o out.stl model.scad   # render with a preset
scadr -L C:\my\libraries -o out.stl model.scad
```

Messages, file formats and exit codes follow OpenSCAD's.

## Build and run

Windows 10/11 only for now (the code is meant to be portable to macOS and Linux, not yet tried).

- [Rust](https://rustup.rs) via `rustup`: the exact version (1.99) is installed automatically
  thanks to `rust-toolchain.toml`.
- [Visual Studio Build Tools 2022](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
  with the **"Desktop development with C++"** workload (needed to compile Manifold).
- [CMake](https://cmake.org) 3.18 or later on the `PATH`.
- A GPU with Vulkan or DirectX 12.
- Optional, only to regenerate the tests' expected results:
  [OpenSCAD Nightly](https://openscad.org/downloads.html#snapshots).

```powershell
git clone https://github.com/paulkada-coding/PromptSCAD.git
cd PromptSCAD
cargo run -p app                          # start the app
cargo run -p app -- examples\desk_organizer.scad  # open a file directly
cargo build --release -p app -p scadr     # optimized executables in target\release
```

The first build takes a few minutes (Manifold is C++); later builds are fast.

## Tests

```powershell
cargo test --workspace                            # unit and integration tests
cargo build -p scadr; cargo run -p compat-runner  # text suite against OpenSCAD
cargo run -p compat-runner -- --params            # Customizer suite against OpenSCAD
cargo run -p compat-runner -- --geometry -v       # geometry suite against OpenSCAD
cargo clippy --workspace --all-targets
cargo fmt --all --check
```

The compatibility suites compare our output with OpenSCAD's output stored in `tests/compat`
(details in [tests/compat/README.md](tests/compat/README.md)); OpenSCAD is only needed to add
new cases. GitHub Actions CI runs all of these checks.

## Source code

```
crates/
  scad-syntax/     lexer, parser with a lossless syntax tree (rowan), AST, code edits
  scad-customizer/ Customizer parameters, .param export, presets
  scad-eval/       interpreter and builtin functions
  scad-font/       fonts, shaping and outlines for text()
  geometry/        meshes, CSG tree with references to the source code
  manifold/        Manifold CSG kernel (C++, vendored) with safe Rust bindings
  mesher/          CSG tree → meshes, OpenSCAD-identical tessellation
  mesh-io/         STL/OFF/3MF reading and writing
  render/          wgpu rendering (also windowless, to PNG)
  viewer/          interactive 3D viewport widget, shared by desktop and web
  web-viewer/      the viewer in a web page (WebAssembly) with a JavaScript API
  scadr/           command-line executable
  app/             egui user interface
tools/
  compat-runner/   automatic comparison with OpenSCAD
tests/compat/      test cases and OpenSCAD's expected results
examples/          example models
docs/              technical notes and work plan
```

Developer documentation:
- [CLAUDE.md](CLAUDE.md): decisions, architecture, status and commands.
- [docs/next-steps.md](docs/next-steps.md): detailed next steps and project rules.
- [docs/openscad-behavior.md](docs/openscad-behavior.md): OpenSCAD's behavior observed from the
  outside, used as the specification.
- [docs/web.md](docs/web.md): WebAssembly status, rules and plan.

## Roadmap

1. [x] Foundations: window, GPU viewer, STL
2. [x] Complete OpenSCAD language
3. [x] 3D rendering and STL export
4. [x] Customizer: parameters from comments, sliders, presets
5. [ ] OBJ import and export, PNG `surface` (3MF, SVG and DXF done)
6. [ ] Compatibility with real-world libraries (BOSL2, MCAD)
7. [ ] Integrated AI assistant (Claude, Gemini)
8. [x] Direct modelling: selection, object tools, push/pull, fillets, sketches

## Contributing

The engine is developed **clean-room**: it is based on OpenSCAD's documentation and on the
observed behavior of its executable, without copying its source code. Please read the rules in
[docs/next-steps.md](docs/next-steps.md) before contributing.

## License

Released under the [GNU GPL v3.0 or later](LICENSE).

Third-party components included in the repository:

| Component | Path | License |
|---|---|---|
| [Manifold](https://github.com/elalish/manifold) 4.0.0 | `crates/manifold/vendor/manifold` | Apache-2.0 |
| Manifold 3.5.5, polygon triangulator only | `crates/manifold/vendor/manifold-3.5-triangulator` | Apache-2.0 |
| [Clipper2](https://github.com/AngusJohnson/Clipper2) | `crates/manifold/vendor/clipper2` | BSL-1.0 |
| [eframe and egui-wgpu](https://github.com/emilk/egui) 0.38.1, adapted to wgpu 31 | `third_party` | MIT OR Apache-2.0 |
| [Lucide](https://lucide.dev) icons, some adapted | `crates/app/assets/icons` | ISC, MIT |
| [Liberation Fonts](https://github.com/liberationfonts/liberation-fonts) 2.00.1 | `crates/scad-font/fonts` | SIL OFL 1.1 |

The colors of the app come from HyperTask (MIT): see [docs/third-party.md](docs/third-party.md).
Rust dependencies are listed in `Cargo.lock`, each under its own license.

This project is not affiliated with the OpenSCAD project. OpenSCAD is only used as a reference
for compatibility testing.
