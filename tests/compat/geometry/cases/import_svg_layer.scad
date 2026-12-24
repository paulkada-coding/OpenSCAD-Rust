// layer and id filters, page units, viewBox offset, dpi, center
linear_extrude(3) import("data/layers.svg", layer = "Outline");
translate([0, 0, 5]) linear_extrude(1) import("data/layers.svg", id = "hole", dpi = 96);
translate([0, 0, 10]) linear_extrude(1) import("data/layers.svg", center = true, $fn = 8);
