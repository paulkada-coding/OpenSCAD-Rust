// layer, origin, scale, center
linear_extrude(1) import("data/clean.dxf", layer = "cut", origin = [40, 20], scale = 2);
translate([50, 0]) linear_extrude(1) import("data/clean.dxf", scale = 0.5, origin = [3, 4]);
translate([100, 0]) linear_extrude(1) import("data/clean.dxf", center = true);
linear_extrude(1) import("data/nothing.dxf");
