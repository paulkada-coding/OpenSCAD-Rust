// curve subdivision: defaults, $fn, $fa/$fs, scaled
linear_extrude(1) import("data/curves.svg");
translate([100, 0]) linear_extrude(1) import("data/curves.svg", $fn = 14);
translate([200, 0]) linear_extrude(1) import("data/curves.svg", $fa = 7, $fs = 0.8);
