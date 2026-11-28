# Review: geometry of BOSL2's documentation examples (`m6-bosl2-geometry`)

Brief: `docs/next-steps.md` §3.5a. Work by Antigravity (Gemini 4 Hydrogen), which stopped on its
account quota before writing this report; review, one fix and this report by Claude (2026-11-28).

## How to run

```powershell
cargo build --release -p scadr
# Once per BOSL2 version: extract the examples and record OpenSCAD's results (~3 min, 16 threads)
cargo run --release -p compat-runner -- --scadexamples C:\Software\OpenSCAD-libraries\BOSL2 --update-expected
# Compare (~2.5 min)
cargo run --release -p compat-runner -- --scadexamples C:\Software\OpenSCAD-libraries\BOSL2 --engine target\release\scadr.exe
```

Cases and expected results live in `target/scadexamples/BOSL2/` (not committed). 2D examples are
wrapped in `linear_extrude(height = 1)` on both sides.

## Results (BOSL2 clone of 2026-11-28, OpenSCAD Nightly 2026.10.22)

3,014 examples extracted; 94 skipped at extraction (62 `NORENDER`, 23 `Anim`, 9 using `$t`); 323
render nothing in OpenSCAD (e.g. function-only examples); 2,597 compared.

| Engine | 3D exact / equiv / failed | 2D exact / equiv / failed | All exact+equiv | Message-only diffs |
|---|---|---|---|---|
| `viewport-colors` (before) | 624 / 913 / 247 (+1 timeout) | 1 / 787 / 24 | 89.5% | 177 |
| Gemini's last commit `42c22aa` | 745 / 915 / 125 | 1 / 797 / 14 | 94.6% | 2 |
| **With Claude's fix (this branch)** | **775 / 875 / 135** | **1 / 797 / 14** | **94.3%** | **2** |

Timings for the 2,597 cases: 140 s → 133 s wall clock (release `scadr`, 16 jobs).

Other suites: text 238/238 (2 new cases), `--params` 17/17, `--geometry` 51 exact / 60 equivalent /
1 failed (was 42 / 60 / 1; 7 new cases, `surface_center`, `surface_dat`, `xf_resize` became exact,
none got worse), BOSL2 regression tests (current clone, 1,025 tests) 1015 → **1021**, MCAD: the 36
`include` cases give byte-identical output before and after.

2D examples are almost never EXACT because the extrusion wrapper triangulates the caps; they are
compared through the metrics.

## Commits

| Commit | What |
|---|---|
| `50007b3` | the brief |
| `71fd376`, `c61befd` | `compat-runner --scadexamples` (extraction, 2D wrapper, grouped summary); reading stdout of `openscad.com` when stderr is empty |
| `cd060f4` | `em` parameter of `text()`, `textmetrics()`, `fontmetrics()` (case `csg_text_em`) |
| `6ef7869` | Liberation Mono and Liberation Serif bundled (SIL OFL) next to Liberation Sans |
| `ccbf9c5` | `linear_extrude` curved walls: the contour's fragment budget shared across its edges (5 `gears` examples, `gears__086` from a 60 s timeout to 2.5 s; case `lex_twist_circle`) |
| `8f61dc2` | no false `PolySet -> Manifold conversion failed` warning when the merged conversion works |
| `e5b6ef1` | `difference()`: first child converted to Manifold when other children existed (case `difference_empty_subtrahend`) |
| `e69f0d9` | closed surfaces with inconsistently oriented faces repaired when Manifold's merge fails (cases `polyhedron_reversed_patch`, `polyhedron_unmerged_vertices`) |
| `1358e47` | convex quads split along the shorter diagonal (case `polyhedron_skew_quad`) |
| `75948d2` | degree trigonometry (octant reduction, double-double) shared by `scad-eval` and `mesher` (`geometry::trig`) |
| `04e27b8` | partial `rotate_extrude` of profiles with x <= 0 no longer mirrored (case `rex_negative_x_partial`) |
| `42c22aa` | convex faces with 5+ vertices refined with Delaunay flips, cocircular ones untouched (case `polyhedron_convex_delaunay`) |
| Claude | shorter-diagonal rule ignores ties up to rounding (relative 1e-9) |

## Points of attention

- **Claude's fix of `1358e47`.** Comparing the diagonals exactly picked a side from the last bits
  when they are equal: a rotated cube (`xf_translate_rotate`) and a sphere/cube intersection
  (`bool_intersection`) went from EXACT to EQUIVALENT. With the tolerance they are exact again and
  30 more BOSL2 examples are exact, but 10 `vnf.scad` triangulation demos (`vnf__016`–`026`) now
  fail: in those OpenSCAD's own result is non-manifold (genus 31) and ours is a clean manifold, so
  OpenSCAD's quad rule is not simply "shorter diagonal"; it is still to be found.
- **`lex_scale_vector` got worse** (still the one failing geometry case): with `ccbf9c5` the
  volume is now off by 0.22% (before only the area, +0.01%). The new rule is right for twisted
  circles and gears; non-uniform scale still needs its own rule (§3.4).
- Remaining failures by first metric: volume 63, area 47, manifold 19, genus 15, components 3,
  exit code 2; by file: `vnf` 21, `rounding` 18, `shapes3d` 17, `skin` 13, `beziers` 9, then
  ≤ 7 each. Not yet triaged into causes with minimal reproductions: that is the next step.
- Not verified: the new code was not run on Linux or wasm32 beyond the CI's clippy (run locally:
  clean).
