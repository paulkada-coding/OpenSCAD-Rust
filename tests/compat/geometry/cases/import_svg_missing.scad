// no such file, filter without a match, invalid dpi
linear_extrude(1) import("data/nothing.svg");
linear_extrude(1) import("data/layers.svg", layer = "Nope");
linear_extrude(1) import("data/layers.svg", dpi = 0, $fn = 9);
